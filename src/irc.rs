//! Conexão com o chat da Twitch (IRC sobre TLS), só leitura: entra no canal e fica. É isso que faz o
//! RubinOT contar as Live Coins (testado: 10 coins em ~10 min só com o chat).
use crate::motor::{Chat, Shared};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const HOST: &str = "irc.chat.twitch.tv";

pub enum IrcCmd {
    /// Canal em que ficar (None = sair do chat)
    Canal(Option<String>),
    /// Token novo: reconecta na hora
    Reconectar,
}

enum Fim {
    SemCanal,
    Reconectar,
    AppFechou,
}

struct Falha {
    msg: String,
    login_recusado: bool,
}

fn falha(e: impl std::fmt::Display) -> Falha {
    Falha { msg: e.to_string(), login_recusado: false }
}

type Tls = StreamOwned<ClientConnection, TcpStream>;

// ring: compila sem cmake/nasm (o aws-lc-rs exigiria); o aviso é só sobre pós-quântico
#[allow(deprecated)]
fn tls() -> Arc<ClientConfig> {
    static C: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    C.get_or_init(|| {
        let raizes = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Arc::new(
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .expect("TLS")
                .with_root_certificates(raizes)
                .with_no_client_auth(),
        )
    })
    .clone()
}

pub fn iniciar(sh: Arc<Shared>) -> Sender<IrcCmd> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("chat".into()).spawn(move || laco(sh, rx)).expect("thread do chat");
    tx
}

fn laco(sh: Arc<Shared>, rx: Receiver<IrcCmd>) {
    let mut canal: Option<String> = None;
    let mut espera = Duration::from_secs(10);
    loop {
        if canal.is_none() {
            sh.set_chat(Chat::Desligado);
            match rx.recv() {
                Ok(IrcCmd::Canal(c)) => canal = c,
                Ok(IrcCmd::Reconectar) => {}
                Err(_) => return,
            }
            continue;
        }
        match sessao(&sh, &rx, &mut canal, &mut espera) {
            Ok(Fim::SemCanal) | Ok(Fim::Reconectar) => {}
            Ok(Fim::AppFechou) => return,
            Err(f) => {
                if f.login_recusado {
                    sh.set_chat(Chat::LoginRecusado);
                    espera = Duration::from_secs(300);
                } else {
                    sh.set_chat(Chat::Reconectando);
                }
                sh.log(format!("chat: {}; tentando de novo em {} s", f.msg, espera.as_secs()));
                let fim = Instant::now() + espera;
                espera = (espera * 2).min(Duration::from_secs(300));
                loop {
                    let resta = fim.saturating_duration_since(Instant::now());
                    if resta.is_zero() {
                        break;
                    }
                    match rx.recv_timeout(resta) {
                        Ok(IrcCmd::Canal(c)) => canal = c,
                        Ok(IrcCmd::Reconectar) => break,
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        }
    }
}

fn enviar(s: &mut Tls, linha: &str) -> Result<(), Falha> {
    s.write_all(format!("{linha}\r\n").as_bytes()).map_err(falha)?;
    s.flush().map_err(falha)
}

fn sessao(sh: &Shared, rx: &Receiver<IrcCmd>, canal: &mut Option<String>, espera: &mut Duration) -> Result<Fim, Falha> {
    let (token, login) = sh.credenciais().ok_or_else(|| falha("sem login"))?;
    sh.set_chat(Chat::Conectando);

    let addr = (HOST, 6697).to_socket_addrs().map_err(falha)?.next().ok_or_else(|| falha("DNS sem resposta"))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(15)).map_err(falha)?;
    tcp.set_read_timeout(Some(Duration::from_secs(15))).map_err(falha)?;
    tcp.set_write_timeout(Some(Duration::from_secs(15))).map_err(falha)?;
    let conn = ClientConnection::new(tls(), ServerName::try_from(HOST).expect("host")).map_err(falha)?;
    let mut s = StreamOwned::new(conn, tcp);
    while s.conn.is_handshaking() {
        s.conn.complete_io(&mut s.sock).map_err(falha)?;
    }
    enviar(&mut s, "CAP REQ :twitch.tv/membership")?;
    enviar(&mut s, &format!("PASS oauth:{token}"))?;
    enviar(&mut s, &format!("NICK {login}"))?;
    // Leitura com timeout curto para atender os comandos do motor entre uma linha e outra
    s.sock.set_read_timeout(Some(Duration::from_secs(1))).map_err(falha)?;

    let eu = format!(":{login}!");
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut pronto = false;
    let mut no_canal: Option<String> = None;
    let mut ultimo_dado = Instant::now();
    let mut ultimo_ping = Instant::now();

    loop {
        match s.read(&mut tmp) {
            Ok(0) => return Err(falha("a Twitch fechou a conexão")),
            Ok(n) => {
                ultimo_dado = Instant::now();
                buf.extend_from_slice(&tmp[..n]);
                while let Some(p) = buf.windows(2).position(|w| w == b"\r\n") {
                    let linha = String::from_utf8_lossy(&buf[..p]).into_owned();
                    buf.drain(..p + 2);
                    if let Some(resto) = linha.strip_prefix("PING") {
                        enviar(&mut s, &format!("PONG{resto}"))?;
                    } else if linha.contains(" 001 ") {
                        pronto = true;
                        *espera = Duration::from_secs(10);
                        sh.set_chat(Chat::Conectado);
                        if let Some(c) = canal.as_deref() {
                            enviar(&mut s, &format!("JOIN #{c}"))?;
                        }
                    } else if linha.starts_with(&eu) && linha.contains(" JOIN #") {
                        let c = linha.rsplit(" JOIN #").next().unwrap_or_default().trim().to_string();
                        sh.log(format!("chat: dentro de #{c}"));
                        sh.set_chat(Chat::Dentro(c.clone()));
                        no_canal = Some(c);
                    } else if linha.contains(" RECONNECT") {
                        return Ok(Fim::Reconectar);
                    } else if linha.contains(" NOTICE ") {
                        let msg = linha.rsplit(" :").next().unwrap_or(&linha).to_string();
                        if msg.contains("authentication failed") || msg.contains("Improperly formatted") {
                            return Err(Falha { msg: format!("login recusado ({msg})"), login_recusado: true });
                        }
                        sh.log(format!("chat: {msg}"));
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(falha(e)),
        }

        loop {
            match rx.try_recv() {
                Ok(IrcCmd::Canal(novo)) => {
                    if novo.is_none() {
                        *canal = None;
                        return Ok(Fim::SemCanal);
                    }
                    if pronto && novo != no_canal {
                        if let Some(velho) = no_canal.take() {
                            enviar(&mut s, &format!("PART #{velho}"))?;
                        }
                        if let Some(c) = novo.as_deref() {
                            enviar(&mut s, &format!("JOIN #{c}"))?;
                        }
                        sh.set_chat(Chat::Conectado);
                    }
                    *canal = novo;
                }
                Ok(IrcCmd::Reconectar) => return Ok(Fim::Reconectar),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(Fim::AppFechou),
            }
        }

        if ultimo_dado.elapsed() > Duration::from_secs(360) {
            return Err(falha("o chat parou de responder"));
        }
        if pronto && ultimo_ping.elapsed() > Duration::from_secs(240) {
            enviar(&mut s, "PING :tmi.twitch.tv")?;
            ultimo_ping = Instant::now();
        }
    }
}
