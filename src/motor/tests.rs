use super::*;

// Exercita os dois laços reais com o catálogo e as respostas do IRC simulados.
#[test]
fn dois_motores_compartilham_catalogo_mas_trocam_de_chat_separadamente() {
    let sh = app(Estado::novo(Config::default()));
    let lista = Arc::new(Mutex::new(Some(Arc::new(vec![live("a"), live("b")]))));
    let [um, dois] = Perfil::TODOS.map(|perfil| {
        let usuario = conta(&perfil.numero().to_string());
        let geracao = sh.mudar(|e| e.reservar(perfil, usuario.clone())).unwrap();
        let ctx = Contexto { app: sh.clone(), perfil };
        let token = Token { access_token: format!("falso-{}", perfil.numero()), refresh_token: None };
        let chat =
            Arc::new(ChatConta { ctx: ctx.clone(), geracao, login: usuario.login.clone(), token: Mutex::new(token.access_token.clone()) });
        let (tx, rx) = mpsc::channel();
        let (irc, eventos) = mpsc::channel();
        let arquivo = Credencial::nova(&std::env::temp_dir().join(crate::twitch::hex(12)), perfil);
        let motor = MotorConta { ctx, rx, lista: lista.clone(), tw: Twitch::new(), arquivo };
        let canal = chat.clone();
        let tarefa = std::thread::spawn(move || rodando(&motor, &usuario, token, canal, irc));
        (tx, eventos, chat, tarefa)
    });
    let esperar_canal = |fila: &Receiver<IrcCmd>, nome: &str| {
        let comando = fila.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(comando, IrcCmd::Canal(Some(c)) if c == nome));
    };
    esperar_canal(&um.1, "a");
    esperar_canal(&dois.1, "a");
    um.2.set_chat(Chat::Dentro("a".into()));
    dois.2.set_chat(Chat::Dentro("a".into()));
    sh.mudar(|e| e.tick(1.0));
    dois.0.send(Cmd::Trocar(Perfil::Dois, "b".into())).unwrap();
    esperar_canal(&dois.1, "b");
    sh.mudar(|e| e.tick(1.0));
    assert_eq!(sh.foto().contas[0].segundos, 2.0);
    assert_eq!(sh.foto().contas[1].segundos, 1.0);
    dois.2.set_chat(Chat::Dentro("b".into()));
    assert!(sh.foto().contas.iter().all(EstadoConta::contando));
    *lista.lock().unwrap() = Some(Arc::new(vec![live("a")]));
    esperar_canal(&dois.1, "a");
    dois.0.send(Cmd::Sair(Perfil::Dois)).unwrap();
    dois.3.join().unwrap();
    assert!(um.1.try_recv().is_err());
    assert!(sh.foto().contas[0].contando());
    um.0.send(Cmd::Sair(Perfil::Um)).unwrap();
    um.3.join().unwrap();
}

fn conta(id: &str) -> Conta {
    Conta { login: format!("usuario{id}"), user_id: id.into() }
}

fn live(nome: &str) -> Live {
    Live {
        login: nome.into(),
        channel_id: nome.into(),
        broadcast_id: "123".into(),
        titulo: "!rubinot".into(),
        viewers: 10,
        game_id: "1".into(),
        game: "RubinOT".into(),
    }
}

fn duas_contas() -> Estado {
    let mut e = Estado::novo(Config::default());
    for p in Perfil::TODOS {
        e.reservar(p, conta(&p.numero().to_string())).unwrap();
        let c = &mut e.contas[p.indice()];
        c.live = Some(live("abc"));
        c.chat = Chat::Dentro("abc".into());
    }
    e
}

fn app(estado: Estado) -> Arc<Shared> {
    Arc::new(Shared { estado: Mutex::new(estado), terminal: false })
}

#[test]
fn mesma_live_por_dez_minutos_e_saida_independente() {
    for p in Perfil::TODOS {
        let mut e = duas_contas();
        for _ in 0..600 {
            assert!(e.tick(1.0));
        }
        assert!(e.contas.iter().all(|c| c.segundos == 600.0));
        let sai = p.indice();
        e.contas[sai].limpar(None);
        assert!(e.tick(1.0));
        assert_eq!(e.contas[sai].segundos, 0.0);
        assert!(e.contas[sai].conta.is_none());
        assert_eq!(e.contas[1 - sai].segundos, 601.0);
        e.contas[1 - sai].limpar(None);
        assert!(!e.tick(1.0));
    }
}

#[test]
fn pausa_suspensao_e_troca_exigem_chat_do_canal_certo() {
    let mut e = duas_contas();
    e.tick(90.0);
    e.contas[1].live = Some(live("outro"));
    e.tick(1.0);
    e.contas[1].chat = Chat::Reconectando;
    e.tick(1.0);
    e.contas[1].chat = Chat::Dentro("outro".into());
    e.tick(1.0);
    assert_eq!(e.contas[0].segundos, 3.0);
    assert_eq!(e.contas[1].segundos, 1.0);
}

#[test]
fn preferidos_seguem_a_ordem() {
    let [primeiro, reserva] = PREFERIDOS;
    let lista = [live("a"), live(reserva), live(primeiro)];
    assert_eq!(escolher(None, false, None, &lista).unwrap().login, primeiro);
    assert_eq!(escolher(Some(&lista[1]), false, None, &lista).unwrap().login, primeiro);
    assert_eq!(escolher(Some(&lista[1]), true, None, &lista).unwrap().login, reserva);
    assert_eq!(escolher(None, false, None, &lista[..2]).unwrap().login, reserva);
}

#[test]
fn escolha_manual_persiste_ate_a_live_terminar() {
    let lista = [live("a"), live("b")];
    let primeira = escolher(None, false, None, &lista).unwrap();
    assert_eq!(primeira.login, "a");
    let segunda = escolher(Some(primeira), false, Some("b"), &lista).unwrap();
    assert_eq!(segunda.login, "b");
    for manual in [true, false] {
        assert_eq!(escolher(Some(segunda), manual, None, &lista), Some(segunda));
        assert_eq!(escolher(Some(segunda), manual, Some("inexistente"), &lista), Some(segunda));
        assert_eq!(escolher(Some(segunda), manual, None, &lista[..1]), Some(primeira));
    }
    assert!(escolher(Some(primeira), true, None, &[]).is_none());
}

// O laço real vai para o canal preferido quando ele abre, mas não tira quem escolheu outro à mão.
#[test]
fn canal_preferido_vence_o_automatico_e_respeita_a_escolha_manual() {
    let sh = app(Estado::novo(Config::default()));
    let lista = Arc::new(Mutex::new(Some(Arc::new(vec![live("a"), live("b")]))));
    let publicar = |nomes: &[&str]| *lista.lock().unwrap() = Some(Arc::new(nomes.iter().map(|n| live(n)).collect()));
    let perfil = Perfil::Um;
    let geracao = sh.mudar(|e| e.reservar(perfil, conta("1"))).unwrap();
    let ctx = Contexto { app: sh.clone(), perfil };
    let token = Token { access_token: "falso".into(), refresh_token: None };
    let chat = Arc::new(ChatConta { ctx: ctx.clone(), geracao, login: "usuario1".into(), token: Mutex::new("falso".into()) });
    let (tx, rx) = mpsc::channel();
    let (irc, eventos) = mpsc::channel();
    let arquivo = Credencial::nova(&std::env::temp_dir().join(crate::twitch::hex(12)), perfil);
    let motor = MotorConta { ctx, rx, lista: lista.clone(), tw: Twitch::new(), arquivo };
    let tarefa = std::thread::spawn(move || rodando(&motor, &conta("1"), token, chat, irc));
    let esperar = |nome: &str| {
        let comando = eventos.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(comando, IrcCmd::Canal(Some(c)) if c == nome), "esperava {nome}");
    };
    esperar("a");
    publicar(&["a", "b", PREFERIDOS[0]]);
    esperar(PREFERIDOS[0]);
    tx.send(Cmd::Trocar(perfil, "b".into())).unwrap();
    esperar("b");
    publicar(&["a", "b", PREFERIDOS[0]]);
    assert!(eventos.recv_timeout(Duration::from_millis(2500)).is_err());
    publicar(&["a", PREFERIDOS[0]]);
    esperar(PREFERIDOS[0]);
    publicar(&["a", "b"]);
    esperar("a");
    tx.send(Cmd::Sair(perfil)).unwrap();
    tarefa.join().unwrap();
}

#[test]
fn reserva_atomica_nao_aceita_mesmo_id_nem_login_vazio() {
    let sh = app(Estado::novo(Config::default()));
    let threads = Perfil::TODOS.map(|p| {
        let sh = sh.clone();
        std::thread::spawn(move || {
            let mut usuario = conta("123");
            usuario.login = format!("nome{}", p.numero());
            sh.mudar(|e| e.reservar(p, usuario)).is_ok()
        })
    });
    let ok = threads.map(|t| t.join().unwrap());
    assert_ne!(ok[0], ok[1]);
    assert_eq!(sh.foto().contas.iter().filter(|c| c.conta.is_some()).count(), 1);
    let mut e = Estado::novo(Config::default());
    assert!(e.reservar(Perfil::Dois, conta("")).is_err());
    assert!(e.reservar(Perfil::Um, Conta { user_id: "5".into(), login: String::new() }).is_err());
}

#[test]
fn comandos_ipc_cancelamento_e_resposta_tardia() {
    let mut e = duas_contas();
    e.contas[1].limpar(None);
    let (tx1, rx1) = mpsc::channel();
    let (tx2, rx2) = mpsc::channel();
    let m = Motor { sh: app(e), tx: [tx1, tx2] };
    let enviar = |cmd| {
        let json = serde_json::to_string(&cmd).unwrap();
        m.enviar(serde_json::from_str(&json).unwrap());
    };
    enviar(Cmd::Entrar(Perfil::Dois));
    enviar(Cmd::Entrar(Perfil::Dois));
    enviar(Cmd::Cancelar(Perfil::Dois));
    assert!(matches!(rx2.try_recv(), Ok(Cmd::Entrar(Perfil::Dois))));
    assert!(matches!(rx2.try_recv(), Ok(Cmd::Cancelar(Perfil::Dois))));
    assert!(rx2.try_recv().is_err());
    assert!(rx1.try_recv().is_err());
    assert!(m.sh.mudar(|e| e.reservar(Perfil::Dois, conta("2"))).is_err());
    assert!(m.sh.foto().contas[0].contando());
    enviar(Cmd::Trocar(Perfil::Um, "b".into()));
    enviar(Cmd::Sair(Perfil::Um));
    assert!(matches!(rx1.try_recv(), Ok(Cmd::Trocar(Perfil::Um, nome)) if nome == "b"));
    assert!(matches!(rx1.try_recv(), Ok(Cmd::Sair(Perfil::Um))));
    assert!(rx2.try_recv().is_err());
}

#[test]
fn botao_de_atualizar_so_age_quando_a_rotina_esta_livre() {
    let m = Motor { sh: app(duas_contas()), tx: [mpsc::channel().0, mpsc::channel().0] };
    let clicar = |antes: Atualizacao| {
        m.sh.atualizacao(antes);
        let json = serde_json::to_string(&Cmd::ProcurarAtualizacao).unwrap();
        m.enviar(serde_json::from_str(&json).unwrap());
        let foto: Estado = serde_json::from_str(&serde_json::to_string(&m.sh.foto()).unwrap()).unwrap();
        foto.atualizacao
    };
    for livre in [Atualizacao::Parada, Atualizacao::EmDia("10:00:00".into()), Atualizacao::Falhou] {
        assert_eq!(clicar(livre), Atualizacao::Procurando);
        assert!(m.sh.atualizacao_pedida());
    }
    for ocupada in [Atualizacao::Indisponivel, Atualizacao::Baixando("9.9.9".into())] {
        assert_eq!(clicar(ocupada.clone()), ocupada);
        assert!(!m.sh.atualizacao_pedida());
    }
    assert!(m.sh.foto().contas.iter().all(EstadoConta::contando));
}

#[test]
fn codigo_de_uma_conta_por_vez() {
    let mut e = Estado::novo(Config::default());
    for c in &mut e.contas {
        c.limpar(None);
    }
    assert!(e.iniciar_login(Perfil::Um));
    assert!(!e.iniciar_login(Perfil::Dois));
    e.contas[0].fase = Fase::AguardandoCodigo { codigo: "abc".into(), uri: "https://example.com".into() };
    assert!(!e.iniciar_login(Perfil::Dois));
    e.contas[0].limpar(None);
    assert!(e.iniciar_login(Perfil::Dois));
}

#[test]
fn chats_credenciais_e_renovacao_sao_isolados() {
    let sh = app(duas_contas());
    let [a, b] = Perfil::TODOS.map(|perfil| ChatConta {
        ctx: Contexto { app: sh.clone(), perfil },
        geracao: 0,
        login: format!("usuario{}", perfil.numero()),
        token: Mutex::new(format!("segredo{}", perfil.numero())),
    });
    *b.token.lock().unwrap() = "renovado".into();
    assert_eq!(a.credenciais().unwrap(), ("segredo1".into(), "usuario1".into()));
    assert_eq!(b.credenciais().unwrap(), ("renovado".into(), "usuario2".into()));
    sh.mudar(|e| e.cfg.reforco = true);
    assert!(a.ctx.reforco());
    assert!(!b.ctx.reforco());
    let json = serde_json::to_string(&sh.foto()).unwrap();
    assert!(!json.contains("segredo") && !json.contains("renovado"));
    let foto: Estado = serde_json::from_str(&json).unwrap();
    assert!(foto.contas.iter().all(EstadoConta::contando));
    sh.mudar(|e| {
        e.contas[1].limpar(None);
        e.reservar(Perfil::Dois, conta("3")).unwrap();
    });
    b.set_chat(Chat::Dentro("abc".into()));
    assert!(b.credenciais().is_none());
    assert!(sh.foto().contas[1].chat == Chat::Desligado);
    assert!(sh.foto().contas[0].contando());
}

#[test]
fn credenciais_em_disco_preservam_formato_legado_e_sobrevivem_ao_reinicio() {
    let dir = std::env::temp_dir().join(format!("rubinot-test-{}", crate::twitch::hex(12)));
    let t = |nome: &str| Token { access_token: nome.into(), refresh_token: Some(format!("r-{nome}")) };
    let [a, b] = Perfil::TODOS.map(|p| Credencial::nova(&dir, p));
    a.salvar(&t("primeiro")).unwrap();
    assert!(dir.join("token.dat").is_file());
    assert!(b.carregar().unwrap().is_none());
    b.salvar(&t("segundo")).unwrap();
    b.salvar(&t("renovado")).unwrap();
    assert_eq!(a.carregar().unwrap().unwrap().access_token, "primeiro");
    a.apagar().unwrap();
    assert!(a.carregar().unwrap().is_none());
    let restaurada = Credencial::nova(&dir, Perfil::Dois).carregar().unwrap().unwrap();
    assert_eq!(restaurada.refresh_token.as_deref(), Some("r-renovado"));
    b.apagar().unwrap();
    std::fs::remove_dir(dir).unwrap();
}
