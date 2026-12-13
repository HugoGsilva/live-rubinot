//! O "motor": login, escolha do canal a cada minuto, modo reforço e o estado que a tela mostra.
use crate::irc::{self, IrcCmd};
use crate::store::{self, Config};
use crate::twitch::{Conta, Hls, Live, Token, Twitch, Validacao};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Fase {
    Iniciando,
    Deslogado,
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

#[derive(Clone, Serialize, Deserialize)]
pub struct Estado {
    pub fase: Fase,
    pub conta: Option<Conta>,
    pub live: Option<Live>,
    pub chat: Chat,
    /// Segundos dentro do chat de uma live válida nesta sessão
    pub segundos: f64,
    pub player_ok: u64,
    pub minuto_ok: u64,
    pub cfg: Config,
    pub log: VecDeque<String>,
    /// Sobe quando alguém pede para trazer a janela para a frente
    pub foco: u64,
    /// RAM do processo de fundo (preenchida ao mandar para a janela)
    #[serde(default)]
    pub ram_mb: Option<u64>,
}

impl Estado {
    pub fn contando(&self) -> bool {
        self.fase == Fase::Rodando && self.live.is_some() && matches!(self.chat, Chat::Dentro(_))
    }
}

pub struct Shared {
    estado: Mutex<Estado>,
    token: Mutex<Option<Token>>,
    terminal: bool,
}

impl Shared {
    pub fn foto(&self) -> Estado {
        self.estado.lock().unwrap().clone()
    }

    fn ver<R>(&self, f: impl FnOnce(&Estado) -> R) -> R {
        f(&self.estado.lock().unwrap())
    }

    fn mudar(&self, f: impl FnOnce(&mut Estado)) {
        f(&mut self.estado.lock().unwrap());
    }

    pub fn log(&self, msg: impl AsRef<str>) {
        let linha = format!("[{}] {}", crate::util::agora_hms(), msg.as_ref());
        if self.terminal {
            println!("{linha}");
        }
        store::anexar_log(&format!("{} {linha}", crate::util::hoje()));
        self.mudar(|e| {
            e.log.push_back(linha);
            while e.log.len() > 200 {
                e.log.pop_front();
            }
        });
    }

    pub fn set_chat(&self, c: Chat) {
        let mudou = self.ver(|e| e.chat != c);
        if mudou {
            self.mudar(|e| e.chat = c);
        }
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn pedir_foco(&self) {
        self.mudar(|e| e.foco += 1);
    }

    /// (token, login) para o chat
    pub fn credenciais(&self) -> Option<(String, String)> {
        let token = self.token.lock().unwrap().as_ref()?.access_token.clone();
        let login = self.ver(|e| e.conta.as_ref().map(|c| c.login.clone()))?;
        Some((token, login))
    }
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Serialize, Deserialize)]
pub enum Cmd {
    Entrar,
    Sair,
    Reforco(bool),
    IniciarComWindows(bool),
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Clone)]
pub struct Motor {
    pub sh: Arc<Shared>,
    tx: Sender<Cmd>,
}

impl Motor {
    pub fn iniciar(terminal: bool) -> Motor {
        let cfg = store::carregar_config();
        let sh = Arc::new(Shared {
            estado: Mutex::new(Estado {
                fase: Fase::Iniciando,
                conta: None,
                live: None,
                chat: Chat::Desligado,
                segundos: 0.0,
                player_ok: 0,
                minuto_ok: 0,
                cfg,
                log: VecDeque::new(),
                foco: 0,
                ram_mb: None,
            }),
            token: Mutex::new(None),
            terminal,
        });
        sh.log(format!("Live RubinOT v{} iniciado", env!("CARGO_PKG_VERSION")));
        let (tx, rx) = mpsc::channel();
        let irc_tx = irc::iniciar(sh.clone());
        let sh2 = sh.clone();
        std::thread::Builder::new().name("motor".into()).spawn(move || motor(sh2, rx, irc_tx)).expect("thread do motor");
        Motor { sh, tx }
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn enviar(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

/// Espera até `dur` atendendo os ajustes; devolve Entrar/Sair na hora em que chegarem
fn esperar(sh: &Shared, rx: &Receiver<Cmd>, dur: Duration) -> Option<Cmd> {
    let fim = Instant::now() + dur;
    loop {
        let resta = fim.saturating_duration_since(Instant::now());
        if resta.is_zero() {
            return None;
        }
        match rx.recv_timeout(resta) {
            Ok(Cmd::Reforco(b)) => {
                sh.mudar(|e| e.cfg.reforco = b);
                store::salvar_config(&sh.ver(|e| e.cfg.clone()));
                sh.log(if b {
                    "modo reforço ligado: chat + player falso + minuto assistido"
                } else {
                    "modo reforço desligado: só chat"
                });
            }
            Ok(Cmd::IniciarComWindows(b)) => match store::iniciar_com_windows(b) {
                Ok(()) => {
                    sh.mudar(|e| e.cfg.iniciar_com_windows = b);
                    sh.log(if b { "vai abrir junto com o Windows" } else { "não abre mais com o Windows" });
                }
                Err(e) => sh.log(format!("iniciar com o Windows: {e}")),
            },
            Ok(c) => return Some(c),
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(resta);
                return None;
            }
        }
    }
}

fn motor(sh: Arc<Shared>, rx: Receiver<Cmd>, irc: Sender<IrcCmd>) {
    let tw = Twitch::new();
    loop {
        let conta = autenticar(&sh, &rx, &tw);
        sh.mudar(|e| {
            e.fase = Fase::Rodando;
            e.conta = Some(conta.clone());
        });
        sh.log(format!("logado como {}", conta.login));
        rodando(&sh, &rx, &tw, &irc, &conta);
        crate::util::manter_acordado(false);
        let _ = irc.send(IrcCmd::Canal(None));
        sh.mudar(|e| {
            e.live = None;
            e.conta = None;
        });
    }
}

fn autenticar(sh: &Shared, rx: &Receiver<Cmd>, tw: &Twitch) -> Conta {
    loop {
        if let Some(t) = store::carregar_token() {
            match tw.validar(&t.access_token) {
                Ok(Validacao::Valido(c)) => {
                    *sh.token.lock().unwrap() = Some(t);
                    return c;
                }
                Ok(Validacao::Invalido) => {
                    let novo = t.refresh_token.as_deref().map(|r| tw.renovar(r));
                    match novo {
                        Some(Ok(Some(n))) => {
                            store::salvar_token(&n);
                            continue;
                        }
                        Some(Err(e)) => {
                            sem_conexao(sh, rx, e);
                            continue;
                        }
                        _ => {
                            store::apagar_token();
                            sh.log("a sessão da Twitch expirou; entre de novo");
                        }
                    }
                }
                Err(e) => {
                    sem_conexao(sh, rx, e);
                    continue;
                }
            }
        }

        sh.mudar(|e| e.fase = Fase::Deslogado);
        if !sh.terminal {
            while !matches!(esperar(sh, rx, Duration::from_secs(3600)), Some(Cmd::Entrar)) {}
        }
        if let Some(t) = login_por_codigo(sh, rx, tw) {
            store::salvar_token(&t);
        }
    }
}

fn sem_conexao(sh: &Shared, rx: &Receiver<Cmd>, e: String) {
    sh.log(format!("sem conexão com a Twitch ({e}); tentando de novo em 30 s"));
    sh.mudar(|est| est.fase = Fase::SemConexao(e));
    esperar(sh, rx, Duration::from_secs(30));
}

fn login_por_codigo(sh: &Shared, rx: &Receiver<Cmd>, tw: &Twitch) -> Option<Token> {
    let d = match tw.iniciar_dispositivo() {
        Ok(d) => d,
        Err(e) => {
            sem_conexao(sh, rx, e);
            return None;
        }
    };
    sh.log(format!("abra {} e confirme o código {}", d.uri, d.user_code));
    sh.mudar(|e| e.fase = Fase::AguardandoCodigo { codigo: d.user_code.clone(), uri: d.uri.clone() });
    let fim = Instant::now() + Duration::from_secs(d.expira_em);
    while Instant::now() < fim {
        if let Some(Cmd::Sair) = esperar(sh, rx, Duration::from_secs(d.intervalo)) {
            sh.log("login cancelado");
            return None;
        }
        match tw.trocar_codigo(&d.device_code) {
            Ok(Some(t)) => return Some(t),
            Ok(None) => {}
            Err(e) => {
                sh.log(format!("login: {e}"));
                return None;
            }
        }
    }
    sh.log("o código expirou");
    None
}

fn rodando(sh: &Shared, rx: &Receiver<Cmd>, tw: &Twitch, irc: &Sender<IrcCmd>, conta: &Conta) {
    let canal_fixo = std::env::var("CANAL").ok().map(|c| c.trim().to_lowercase()).filter(|c| !c.is_empty());
    let mut token = sh.token.lock().unwrap().clone().expect("token");
    let mut live: Option<Live> = None;
    let mut hls = Hls::default();
    let mut spade_url: Option<String> = None;
    let mut avisou_sem_live = false;
    let agora = Instant::now();
    let (mut prox_canais, mut prox_player, mut prox_minuto) = (agora, agora, agora);
    let mut prox_token = agora + Duration::from_secs(3600);
    let mut prox_status = agora + Duration::from_secs(300);
    let mut ultimo_tick = agora;
    let mut ultimo_relogio = SystemTime::now();
    let mut acordado = false;
    let mut forcou_token: Option<Instant> = None;
    let _ = irc.send(IrcCmd::Reconectar);

    loop {
        if let Some(Cmd::Sair) = esperar(sh, rx, Duration::from_secs(1)) {
            store::apagar_token();
            *sh.token.lock().unwrap() = None;
            sh.log("você saiu da conta");
            return;
        }
        let agora = Instant::now();
        let dt = (agora - ultimo_tick).as_secs_f64();
        ultimo_tick = agora;
        // O relógio de parede anda mesmo com o PC suspenso: um salto grande = o app ficou congelado
        let relogio = SystemTime::now();
        let pausa = relogio.duration_since(ultimo_relogio).unwrap_or_default().as_secs().max(dt as u64);
        ultimo_relogio = relogio;
        if pausa >= 90 {
            sh.log(format!("o app ficou parado {} min (PC suspenso ou travado); reconectando", pausa / 60));
            prox_canais = agora;
            let _ = irc.send(IrcCmd::Reconectar);
        }
        // Não conta o tempo em que ficou parado
        if dt < 60.0 {
            let mut e = sh.estado.lock().unwrap();
            if e.contando() {
                e.segundos += dt;
            }
        }

        if agora >= prox_canais {
            prox_canais = agora + Duration::from_secs(60);
            match tw.lives(canal_fixo.as_deref()) {
                Ok(lista) => {
                    let mesma = live.as_ref().and_then(|a| lista.iter().find(|l| l.login == a.login)).cloned();
                    if mesma.is_some() {
                        live = mesma;
                    } else {
                        let nova = lista.into_iter().next();
                        match &nova {
                            Some(n) => {
                                sh.log(format!("canal: {} ({} espectadores)", n.login, n.viewers));
                                avisou_sem_live = false;
                            }
                            None if !avisou_sem_live => {
                                sh.log("nenhuma live com !rubinot agora; procurando a cada minuto");
                                avisou_sem_live = true;
                            }
                            None => {}
                        }
                        hls = Hls::default();
                        let _ = irc.send(IrcCmd::Canal(nova.as_ref().map(|l| l.login.clone())));
                        live = nova;
                    }
                    let l = live.clone();
                    sh.mudar(|e| e.live = l);
                }
                Err(e) => {
                    sh.log(format!("lista de lives: {e}"));
                    prox_canais = agora + Duration::from_secs(20);
                }
            }
        }

        // Com live para assistir, o PC não pode dormir (senão o app congela e para de contar)
        if live.is_some() != acordado {
            acordado = live.is_some();
            crate::util::manter_acordado(acordado);
            if acordado {
                sh.log("o PC não vai dormir enquanto houver live (a tela pode apagar)");
            }
        }

        // Chat recusou o login: o token pode ter vencido antes da checagem de hora em hora
        if sh.ver(|e| e.chat == Chat::LoginRecusado) && forcou_token.is_none_or(|t| t.elapsed() > Duration::from_secs(300)) {
            forcou_token = Some(agora);
            prox_token = agora;
        }

        if let Some(l) = live.as_ref().filter(|_| sh.ver(|e| e.cfg.reforco)) {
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
                        store::salvar_token(&novo);
                        *sh.token.lock().unwrap() = Some(novo.clone());
                        token = novo;
                        let _ = irc.send(IrcCmd::Reconectar);
                        sh.log("sessão da Twitch renovada");
                    }
                    Some(Err(e)) => {
                        sh.log(format!("renovar sessão: {e}; tentando de novo em 5 min"));
                        prox_token = agora + Duration::from_secs(300);
                    }
                    _ => {
                        store::apagar_token();
                        *sh.token.lock().unwrap() = None;
                        sh.log("a Twitch encerrou a sessão; entre de novo");
                        return;
                    }
                },
                Err(_) => prox_token = agora + Duration::from_secs(300),
            }
        }

        if agora >= prox_status {
            prox_status = agora + Duration::from_secs(300);
            let e = sh.foto();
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
