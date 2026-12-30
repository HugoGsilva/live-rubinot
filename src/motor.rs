//! O "motor": login, escolha do canal a cada minuto, modo reforço e o estado que a tela mostra.
use crate::irc::{self, IrcCmd};
use crate::store::{self, Config, Credencial, Perfil};
use crate::twitch::{Conta, Hls, Live, PREFERIDOS, Token, Twitch, Validacao};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Fase {
    Iniciando,
    Deslogado,
    Autorizando,
    Cancelando,
    AguardandoCodigo { codigo: String, uri: String },
    Rodando,
    SemConexao(String),
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Chat {
    Desligado,
    Conectando,
    Conectado,
    Dentro(String),
    Reconectando,
    LoginRecusado,
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Atualizacao {
    /// Não é a cópia instalada (ou é o modo terminal): aqui o app não se atualiza
    Indisponivel,
    Parada,
    Procurando,
    Baixando(String),
    /// Hora da checagem, para um resultado antigo não passar por atual
    EmDia(String),
    Falhou,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct EstadoConta {
    pub fase: Fase,
    pub aviso: Option<String>,
    pub conta: Option<Conta>,
    pub live: Option<Live>,
    pub chat: Chat,
    pub canais: Vec<String>,
    pub segundos: f64,
    pub player_ok: u64,
    pub minuto_ok: u64,
    #[serde(skip)]
    geracao: u64,
}

impl EstadoConta {
    fn novo(fase: Fase) -> Self {
        Self {
            fase,
            aviso: None,
            conta: None,
            live: None,
            chat: Chat::Desligado,
            canais: Vec::new(),
            segundos: 0.0,
            player_ok: 0,
            minuto_ok: 0,
            geracao: 0,
        }
    }

    pub fn contando(&self) -> bool {
        self.fase == Fase::Rodando && matches!((&self.live, &self.chat), (Some(l), Chat::Dentro(c)) if c == &l.login)
    }

    pub fn autorizando(&self) -> bool {
        matches!(self.fase, Fase::Autorizando | Fase::AguardandoCodigo { .. } | Fase::Cancelando)
    }

    fn limpar(&mut self, aviso: Option<String>) {
        let geracao = self.geracao + 1;
        *self = Self { aviso, geracao, ..Self::novo(Fase::Deslogado) };
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Estado {
    pub contas: [EstadoConta; 2],
    pub cfg: Config,
    pub log: VecDeque<String>,
    pub foco: u64,
    pub ram_mb: Option<u64>,
    pub atualizacao: Atualizacao,
}

impl Estado {
    fn novo(cfg: Config) -> Self {
        Self {
            contas: Perfil::TODOS.map(|_| EstadoConta::novo(Fase::Iniciando)),
            cfg,
            log: VecDeque::new(),
            foco: 0,
            ram_mb: None,
            atualizacao: Atualizacao::Indisponivel,
        }
    }

    fn iniciar_login(&mut self, p: Perfil) -> bool {
        if self.contas.iter().any(|c| c.autorizando() || c.fase == Fase::Iniciando) {
            return false;
        }
        let c = &mut self.contas[p.indice()];
        if c.fase != Fase::Deslogado {
            return false;
        }
        c.aviso = None;
        c.fase = Fase::Autorizando;
        true
    }

    // Verificação e reserva sob o mesmo mutex, inclusive durante a restauração simultânea.
    fn reservar(&mut self, p: Perfil, conta: Conta) -> Result<u64, &'static str> {
        if conta.user_id.is_empty() || conta.login.is_empty() {
            return Err("A Twitch não identificou a conta. Entre novamente.");
        }
        if self.contas.iter().any(|c| c.conta.as_ref().is_some_and(|a| a.user_id == conta.user_id)) {
            return Err("Essa conta já está conectada. Autorize outra conta Twitch.");
        }
        let c = &mut self.contas[p.indice()];
        if c.fase == Fase::Cancelando {
            return Err("Login cancelado.");
        }
        c.fase = Fase::Rodando;
        c.conta = Some(conta);
        c.aviso = None;
        Ok(c.geracao)
    }

    fn tick(&mut self, dt: f64) -> bool {
        for c in &mut self.contas {
            if dt < 60.0 && c.contando() {
                c.segundos += dt;
            }
        }
        self.contas.iter().any(|c| c.live.is_some())
    }
}

pub struct Shared {
    estado: Mutex<Estado>,
    terminal: bool,
}

impl Shared {
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn foto(&self) -> Estado {
        self.estado.lock().unwrap().clone()
    }

    fn mudar<R>(&self, f: impl FnOnce(&mut Estado) -> R) -> R {
        f(&mut self.estado.lock().unwrap())
    }

    pub fn log(&self, msg: impl AsRef<str>) {
        let linha = format!("[{}] {}", crate::util::agora_hms(), msg.as_ref());
        if self.terminal {
            println!("{linha}");
        }
        if !cfg!(test) {
            store::anexar_log(&format!("{} {linha}", crate::util::hoje()));
        }
        self.mudar(|e| {
            e.log.push_back(linha);
            while e.log.len() > 200 {
                e.log.pop_front();
            }
        });
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn pedir_foco(&self) {
        self.mudar(|e| e.foco += 1);
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn atualizacao(&self, nova: Atualizacao) {
        self.mudar(|e| e.atualizacao = nova);
    }

    /// Alguém clicou em "Procurar atualização" (só a rotina de atualização tira deste estado)
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn atualizacao_pedida(&self) -> bool {
        self.mudar(|e| e.atualizacao == Atualizacao::Procurando)
    }
}

#[derive(Clone)]
struct Contexto {
    app: Arc<Shared>,
    perfil: Perfil,
}

impl Contexto {
    fn mudar<R>(&self, f: impl FnOnce(&mut EstadoConta) -> R) -> R {
        self.app.mudar(|e| f(&mut e.contas[self.perfil.indice()]))
    }

    fn log(&self, msg: impl AsRef<str>) {
        self.app.log(format!("[Conta {}] {}", self.perfil.numero(), msg.as_ref()));
    }

    fn reforco(&self) -> bool {
        self.perfil == Perfil::Um && self.app.mudar(|e| e.cfg.reforco)
    }
}

// Cada login cria uma nova conexão. Um evento atrasado nunca altera a sessão seguinte.
pub struct ChatConta {
    ctx: Contexto,
    geracao: u64,
    login: String,
    token: Mutex<String>,
}

impl ChatConta {
    pub fn set_chat(&self, chat: Chat) {
        self.ctx.mudar(|c| {
            if c.geracao == self.geracao {
                c.chat = chat;
            }
        })
    }

    pub fn credenciais(&self) -> Option<(String, String)> {
        self.ctx.mudar(|c| c.geracao == self.geracao).then(|| (self.token.lock().unwrap().clone(), self.login.clone()))
    }

    pub fn log(&self, msg: impl AsRef<str>) {
        if self.ctx.mudar(|c| c.geracao == self.geracao) {
            self.ctx.log(msg);
        }
    }
}

#[derive(Serialize, Deserialize)]
pub enum Cmd {
    Entrar(Perfil),
    Cancelar(Perfil),
    Sair(Perfil),
    Trocar(Perfil, String),
    Reforco(bool),
    IniciarComWindows(bool),
    ProcurarAtualizacao,
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Clone)]
pub struct Motor {
    pub sh: Arc<Shared>,
    tx: [Sender<Cmd>; 2],
}

fn canal(nome: &str) -> Option<String> {
    std::env::var(nome).ok().map(|c| c.trim().to_lowercase()).filter(|c| !c.is_empty())
}

impl Motor {
    pub fn iniciar(terminal: bool) -> Motor {
        let sh = Arc::new(Shared { estado: Mutex::new(Estado::novo(store::carregar_config())), terminal });
        sh.log(format!("Live RubinOT v{} iniciado", env!("CARGO_PKG_VERSION")));
        let duas = !terminal || std::env::var("CONTAS").as_deref() == Ok("2");
        let canal1 = canal("CANAL");
        let canal2 = canal("CANAL_2").or_else(|| canal1.clone());
        let lista1 = catalogo(sh.clone(), canal1.clone(), if canal1 == canal2 { vec![Perfil::Um, Perfil::Dois] } else { vec![Perfil::Um] });
        let lista2 = if duas && canal1 != canal2 { catalogo(sh.clone(), canal2, vec![Perfil::Dois]) } else { lista1.clone() };
        let listas = [lista1, lista2];
        let tx = Perfil::TODOS.map(|perfil| {
            let (tx, rx) = mpsc::channel();
            let ctx = Contexto { app: sh.clone(), perfil };
            if perfil == Perfil::Um || duas {
                let lista = listas[perfil.indice()].clone();
                std::thread::Builder::new()
                    .name(format!("motor-{}", perfil.numero()))
                    .spawn(move || motor(ctx, rx, lista))
                    .expect("thread do motor");
            } else {
                ctx.mudar(|c| c.fase = Fase::Deslogado);
            }
            tx
        });
        let app = sh.clone();
        std::thread::spawn(move || relogio(app));
        Motor { sh, tx }
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn enviar(&self, cmd: Cmd) {
        let perfil = match cmd {
            Cmd::Entrar(p) => {
                if !self.sh.mudar(|e| e.iniciar_login(p)) {
                    return;
                }
                p
            }
            Cmd::Cancelar(p) => {
                if !self.sh.mudar(|e| {
                    let c = &mut e.contas[p.indice()];
                    if !c.autorizando() || c.fase == Fase::Cancelando {
                        return false;
                    }
                    c.fase = Fase::Cancelando;
                    true
                }) {
                    return;
                }
                p
            }
            Cmd::Sair(p) | Cmd::Trocar(p, _) => p,
            Cmd::Reforco(b) => {
                let cfg = self.sh.mudar(|e| {
                    e.cfg.reforco = b;
                    e.cfg.clone()
                });
                store::salvar_config(&cfg);
                self.sh.log(if b { "modo reforço ligado para a conta 1" } else { "modo reforço desligado" });
                return;
            }
            Cmd::IniciarComWindows(b) => {
                match store::iniciar_com_windows(b) {
                    Ok(()) => self.sh.mudar(|e| e.cfg.iniciar_com_windows = b),
                    Err(e) => self.sh.log(format!("iniciar com o Windows: {e}")),
                }
                return;
            }
            Cmd::ProcurarAtualizacao => {
                self.sh.mudar(|e| {
                    if matches!(e.atualizacao, Atualizacao::Parada | Atualizacao::EmDia(_) | Atualizacao::Falhou) {
                        e.atualizacao = Atualizacao::Procurando;
                    }
                });
                return;
            }
        };
        let _ = self.tx[perfil.indice()].send(cmd);
    }
}

fn relogio(sh: Arc<Shared>) {
    let mut ultimo = Instant::now();
    let mut parede = SystemTime::now();
    let mut acordado = false;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let agora = Instant::now();
        let dt = (agora - ultimo).as_secs_f64();
        let pausa = parede.elapsed().unwrap_or_default().as_secs() >= 60;
        ultimo = agora;
        parede = SystemTime::now();
        let ativo = sh.mudar(|e| e.tick(if pausa { 0.0 } else { dt }));
        if ativo != acordado {
            crate::util::manter_acordado(ativo);
            acordado = ativo;
        }
    }
}

type Catalogo = Arc<Mutex<Option<Arc<Vec<Live>>>>>;

// Uma consulta pública por filtro, sem bloquear login, chat ou comandos durante a requisição.
fn catalogo(sh: Arc<Shared>, canal: Option<String>, perfis: Vec<Perfil>) -> Catalogo {
    let lista = Arc::new(Mutex::new(None));
    let saida = lista.clone();
    std::thread::spawn(move || {
        let tw = Twitch::new();
        let mut proxima = Instant::now();
        let mut anterior = SystemTime::now();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let suspenso = anterior.elapsed().unwrap_or_default().as_secs() >= 60;
            anterior = SystemTime::now();
            if !sh.mudar(|e| perfis.iter().any(|p| e.contas[p.indice()].fase == Fase::Rodando)) {
                *saida.lock().unwrap() = None;
                proxima = Instant::now();
                continue;
            }
            if !suspenso && Instant::now() < proxima {
                continue;
            }
            let atuais: Vec<String> =
                sh.mudar(|e| perfis.iter().filter_map(|p| e.contas[p.indice()].live.as_ref()).map(|l| l.login.clone()).collect());
            let intervalo = match tw.lives(canal.as_deref(), &atuais) {
                Ok((lives, erro)) => {
                    *saida.lock().unwrap() = Some(Arc::new(lives));
                    match erro {
                        Some(e) => {
                            sh.log(format!("lista de lives incompleta: {e}"));
                            20
                        }
                        None => 60,
                    }
                }
                Err(e) => {
                    sh.log(format!("lista de lives ({}): {e}", canal.as_deref().unwrap_or("time")));
                    20
                }
            };
            proxima = Instant::now() + Duration::from_secs(intervalo);
        }
    });
    lista
}

/// Ordem: o pedido, a live escolhida à mão, os canais preferidos, a live atual e o topo da lista
fn escolher<'a>(atual: Option<&Live>, manual: bool, pedido: Option<&str>, lista: &'a [Live]) -> Option<&'a Live> {
    let achar = |nome: &str| lista.iter().find(|l| l.login == nome);
    let atual = atual.and_then(|a| achar(&a.login));
    pedido
        .and_then(achar)
        .or(atual.filter(|_| manual))
        .or_else(|| PREFERIDOS.into_iter().find_map(achar))
        .or(atual)
        .or_else(|| lista.first())
}

struct MotorConta {
    ctx: Contexto,
    rx: Receiver<Cmd>,
    lista: Catalogo,
    tw: Twitch,
    arquivo: Credencial,
}

fn motor(ctx: Contexto, rx: Receiver<Cmd>, lista: Catalogo) {
    let arquivo = Credencial::nova(&store::pasta(), ctx.perfil);
    let motor = MotorConta { ctx, rx, lista, tw: Twitch::new(), arquivo };
    let MotorConta { ctx, rx, tw, arquivo, .. } = &motor;
    let mut salvo = match arquivo.carregar() {
        Ok(token) => token,
        Err(e) => {
            ctx.log(format!("erro ao abrir credencial: {e}"));
            ctx.mudar(|c| c.aviso = Some("Não foi possível ler o login salvo. Entre novamente.".into()));
            None
        }
    };
    if salvo.is_none() {
        ctx.mudar(|c| c.fase = Fase::Deslogado);
    }
    let mut gravar = false;
    loop {
        let restaurando = salvo.is_some();
        let mut token = if let Some(t) = salvo.take() {
            t
        } else {
            if ctx.app.terminal {
                while !ctx.app.mudar(|e| {
                    if ctx.perfil == Perfil::Dois && e.contas[0].fase == Fase::Deslogado {
                        return false;
                    }
                    e.iniciar_login(ctx.perfil)
                }) {
                    std::thread::sleep(Duration::from_secs(1));
                }
            } else {
                loop {
                    match rx.recv() {
                        Ok(Cmd::Entrar(_)) => break,
                        Ok(_) => continue,
                        Err(_) => return,
                    }
                }
            }
            match login_por_codigo(ctx, rx, tw) {
                Ok(t) => t,
                Err(msg) => {
                    ctx.log(&msg);
                    ctx.mudar(|c| c.limpar(Some(msg)));
                    if ctx.app.terminal {
                        std::thread::sleep(Duration::from_secs(5));
                    }
                    continue;
                }
            }
        };

        gravar |= !restaurando;
        let validacao = match (tw.validar(&token.access_token), token.refresh_token.as_deref()) {
            (Ok(Validacao::Invalido), Some(refresh)) => match tw.renovar(refresh) {
                Ok(Some(novo)) => {
                    token = novo;
                    gravar = true;
                    tw.validar(&token.access_token)
                }
                Ok(None) => Ok(Validacao::Invalido),
                Err(e) => Err(e),
            },
            (outro, _) => outro,
        };
        let conta = match validacao {
            Ok(Validacao::Valido(conta)) => conta,
            Err(e) if restaurando => {
                ctx.log(format!("validação: {e}. Nova tentativa em 30 s"));
                ctx.mudar(|c| c.fase = Fase::SemConexao(e));
                salvo = Some(token);
                std::thread::sleep(Duration::from_secs(30));
                continue;
            }
            resultado => {
                let msg = match resultado {
                    Err(_) => "Falha ao validar o login. Tente novamente.",
                    _ => "A sessão expirou. Entre novamente.",
                };
                let falha = if restaurando { apagar(ctx, arquivo) } else { None };
                ctx.log(msg);
                ctx.mudar(|c| c.limpar(falha.or_else(|| Some(msg.into()))));
                continue;
            }
        };
        let geracao = match ctx.app.mudar(|e| e.reservar(ctx.perfil, conta.clone())) {
            Ok(g) => g,
            Err(msg) => {
                ctx.log(msg);
                ctx.mudar(|c| c.limpar(Some(msg.into())));
                continue;
            }
        };
        if gravar {
            salvar(ctx, arquivo, &token);
            gravar = false;
        }
        ctx.log(format!("logado como {}", conta.login));
        let chat = Arc::new(ChatConta { ctx: ctx.clone(), geracao, login: conta.login.clone(), token: Mutex::new(token.access_token.clone()) });
        let irc = irc::iniciar(chat.clone());
        rodando(&motor, &conta, token, chat, irc);
        let aviso = apagar(ctx, arquivo);
        ctx.mudar(|c| c.limpar(aviso));
    }
}

fn apagar(ctx: &Contexto, arquivo: &Credencial) -> Option<String> {
    if let Err(e) = arquivo.apagar() {
        ctx.log(format!("falha ao apagar o login: {e}"));
        return Some("Falha ao apagar a credencial. O login pode voltar ao reiniciar.".into());
    }
    None
}

fn salvar(ctx: &Contexto, arquivo: &Credencial, token: &Token) {
    if let Err(e) = arquivo.salvar(token) {
        ctx.log(format!("falha ao salvar o login: {e}"));
        ctx.mudar(|c| c.aviso = Some("Login ativo apenas nesta sessão. Falha ao salvar a credencial.".into()));
    }
}

fn login_por_codigo(ctx: &Contexto, rx: &Receiver<Cmd>, tw: &Twitch) -> Result<Token, String> {
    let d = tw.iniciar_dispositivo().map_err(|_| "Falha ao pedir código à Twitch. Tente novamente.")?;
    let ativo = ctx.mudar(|c| {
        if c.fase != Fase::Autorizando {
            return false;
        }
        c.fase = Fase::AguardandoCodigo { codigo: d.user_code.clone(), uri: d.uri.clone() };
        true
    });
    if !ativo {
        return Err("Login cancelado.".into());
    }
    if ctx.app.terminal {
        println!("[Conta {}] Abra {} e confirme o código {}", ctx.perfil.numero(), d.uri, d.user_code);
    }
    let fim = Instant::now() + Duration::from_secs(d.expira_em);
    while Instant::now() < fim {
        match rx.recv_timeout(Duration::from_secs(d.intervalo)) {
            Ok(_) if ctx.mudar(|c| c.fase == Fase::Cancelando) => return Err("Login cancelado.".into()),
            Ok(_) => continue,
            Err(RecvTimeoutError::Disconnected) => return Err("Encerrando.".into()),
            Err(RecvTimeoutError::Timeout) => {}
        }
        match tw.trocar_codigo(&d.device_code) {
            Ok(Some(t)) => return Ok(t),
            Ok(None) => {}
            Err(_) => return Err("A Twitch não autorizou o login. Tente novamente.".into()),
        }
    }
    Err("O código expirou. Tente novamente.".into())
}

fn rodando(motor: &MotorConta, conta: &Conta, mut token: Token, chat: Arc<ChatConta>, irc: Sender<IrcCmd>) {
    let MotorConta { ctx: sh, rx, tw, lista, arquivo } = motor;
    let mut anterior = None;
    let mut live: Option<Live> = None;
    let mut manual = false;
    let mut hls = Hls::default();
    let mut spade_url: Option<String> = None;
    let mut avisou_sem_live = false;
    let agora = Instant::now();
    let (mut prox_player, mut prox_minuto) = (agora, agora);
    let mut prox_token = agora + Duration::from_secs(3600);
    let mut prox_status = agora + Duration::from_secs(300);
    let mut ultimo_relogio = SystemTime::now();
    let mut forcou_token: Option<Instant> = None;

    loop {
        let pedido = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Cmd::Sair(_)) => {
                sh.log("você saiu da conta");
                return;
            }
            Ok(Cmd::Trocar(_, canal)) => Some(canal),
            Err(RecvTimeoutError::Disconnected) => return,
            _ => None,
        };
        let agora = Instant::now();
        if ultimo_relogio.elapsed().unwrap_or_default().as_secs() >= 90 {
            sh.log("o app ficou parado. Reconectando");
            sh.mudar(|c| c.chat = Chat::Reconectando);
            let _ = irc.send(IrcCmd::Reconectar);
        }
        ultimo_relogio = SystemTime::now();
        let ultima = lista.lock().unwrap().clone();
        if let Some(lives) = ultima
            && (pedido.is_some() || anterior.as_ref().is_none_or(|a| !Arc::ptr_eq(a, &lives)))
        {
            let nova = escolher(live.as_ref(), manual, pedido.as_deref(), &lives).cloned();
            // A escolha à mão vale até a live terminar
            let login = nova.as_ref().map(|l| l.login.as_str());
            manual = login.is_some() && (login == pedido.as_deref() || (manual && login == live.as_ref().map(|l| l.login.as_str())));
            sh.mudar(|c| c.canais = lives.iter().map(|l| l.login.clone()).collect());
            anterior = Some(lives);
            if nova.as_ref().map(|l| &l.login) != live.as_ref().map(|l| &l.login) {
                if let Some(l) = &nova {
                    sh.log(format!("canal: {} ({} espectadores)", l.login, l.viewers));
                    avisou_sem_live = false;
                }
                hls = Hls::default();
                spade_url = None;
                sh.mudar(|c| {
                    c.chat = Chat::Desligado;
                    c.live = nova.clone();
                });
                let _ = irc.send(IrcCmd::Canal(nova.as_ref().map(|l| l.login.clone())));
            } else if nova != live {
                sh.mudar(|c| c.live = nova.clone());
            }
            if nova.is_none() && !avisou_sem_live {
                sh.log("nenhuma live com !rubinot agora. Procurando a cada minuto");
                avisou_sem_live = true;
            }
            live = nova;
        }

        // Chat recusou o login: o token pode ter vencido antes da checagem de hora em hora
        if sh.mudar(|e| e.chat == Chat::LoginRecusado) && forcou_token.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
            forcou_token = Some(agora);
            prox_token = agora;
        }

        if let Some(l) = live.as_ref().filter(|_| sh.reforco()) {
            if agora >= prox_player {
                prox_player = agora + Duration::from_secs(20);
                match tw.hls_tick(&token.access_token, l, &mut hls) {
                    Ok(()) => sh.mudar(|e| e.player_ok += 1),
                    Err(e) => sh.log(format!("player falso: {e}")),
                }
            }
            if agora >= prox_minuto {
                prox_minuto = agora + Duration::from_secs(60);
                let url = spade_url.get_or_insert_with(|| tw.spade_url(&l.login)).clone();
                match tw.spade(&url, l, &conta.user_id) {
                    Ok(()) => sh.mudar(|e| e.minuto_ok += 1),
                    Err(e) => sh.log(format!("minuto assistido: {e}")),
                }
            }
        }

        if agora >= prox_token {
            prox_token = agora + Duration::from_secs(3600);
            match tw.validar(&token.access_token) {
                Ok(Validacao::Valido(_)) => {}
                Ok(Validacao::Invalido) => match token.refresh_token.as_deref().map(|r| tw.renovar(r)) {
                    Some(Ok(Some(novo))) => {
                        salvar(sh, arquivo, &novo);
                        *chat.token.lock().unwrap() = novo.access_token.clone();
                        token = novo;
                        let _ = irc.send(IrcCmd::Reconectar);
                        sh.log("sessão da Twitch renovada");
                    }
                    Some(Err(e)) => {
                        sh.log(format!("renovar sessão: {e}; tentando de novo em 5 min"));
                        prox_token = agora + Duration::from_secs(300);
                    }
                    _ => {
                        sh.log("a Twitch encerrou a sessão; entre de novo");
                        return;
                    }
                },
                Err(_) => prox_token = agora + Duration::from_secs(300),
            }
        }

        if agora >= prox_status {
            prox_status = agora + Duration::from_secs(300);
            let e = sh.mudar(|c| c.clone());
            let chat = match &e.chat {
                Chat::Dentro(c) => format!("dentro de #{c}"),
                _ => "fora".into(),
            };
            sh.log(format!(
                "[status] contando há {} min | chat: {chat} | RAM {} MB",
                (e.segundos / 60.0) as u64,
                crate::util::ram_mb().map_or("?".into(), |m| m.to_string())
            ));
        }
    }
}
