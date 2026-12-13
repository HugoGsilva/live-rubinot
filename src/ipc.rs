//! Ponte entre o processo de fundo (motor + ícone) e a janela, que roda em outro processo.
//! Assim, fechar a janela encerra o processo dela e devolve toda a memória do driver de vídeo.
//! Protocolo por linhas em 127.0.0.1: 1ª linha = segredo; "E" → estado em JSON; "C {json}" → comando.
use crate::motor::{Cmd, Estado, Motor};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub fn servidor(motor: Motor) -> io::Result<(u16, String)> {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let porta = l.local_addr()?.port();
    let segredo = crate::twitch::hex(16);
    let s = segredo.clone();
    std::thread::Builder::new().name("ipc".into()).spawn(move || {
        for c in l.incoming().flatten() {
            let (m, s) = (motor.clone(), s.clone());
            std::thread::spawn(move || {
                let _ = atender(c, &m, &s);
            });
        }
    })?;
    Ok((porta, segredo))
}

fn atender(c: TcpStream, m: &Motor, segredo: &str) -> io::Result<()> {
    c.set_nodelay(true)?;
    let mut w = c.try_clone()?;
    let mut r = BufReader::new(c);
    let mut linha = String::new();
    r.read_line(&mut linha)?;
    if linha.trim() != segredo {
        return Ok(());
    }
    loop {
        linha.clear();
        if r.read_line(&mut linha)? == 0 {
            return Ok(());
        }
        let l = linha.trim();
        if l == "E" {
            let mut e = m.sh.foto();
            e.ram_mb = crate::util::ram_mb();
            writeln!(w, "{}", serde_json::to_string(&e).unwrap_or_default())?;
        } else if let Some(json) = l.strip_prefix("C ") {
            if let Ok(cmd) = serde_json::from_str::<Cmd>(json) {
                m.enviar(cmd);
            }
            writeln!(w, "ok")?;
        }
    }
}

pub struct Cliente {
    pub estado: Arc<Mutex<Option<Estado>>>,
    /// false quando o processo de fundo sumiu
    pub vivo: Arc<AtomicBool>,
    tx: Sender<Cmd>,
}

impl Cliente {
    pub fn enviar(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

pub fn conectar(porta: u16, segredo: String, repintar: impl Fn() + Send + 'static) -> Cliente {
    let estado = Arc::new(Mutex::new(None));
    let vivo = Arc::new(AtomicBool::new(true));
    let (tx, rx) = mpsc::channel::<Cmd>();
    let (e2, v2) = (estado.clone(), vivo.clone());
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            let r = (|| -> io::Result<()> {
                let c = TcpStream::connect((Ipv4Addr::LOCALHOST, porta))?;
                c.set_nodelay(true)?;
                c.set_read_timeout(Some(Duration::from_secs(10)))?;
                let mut w = c.try_clone()?;
                let mut r = BufReader::new(c);
                writeln!(w, "{segredo}")?;
                let mut anterior = String::new();
                let mut linha = String::new();
                loop {
                    while let Ok(cmd) = rx.try_recv() {
                        writeln!(w, "C {}", serde_json::to_string(&cmd).unwrap_or_default())?;
                        linha.clear();
                        r.read_line(&mut linha)?;
                    }
                    writeln!(w, "E")?;
                    linha.clear();
                    if r.read_line(&mut linha)? == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    if linha != anterior {
                        if let Ok(e) = serde_json::from_str::<Estado>(&linha) {
                            *e2.lock().unwrap() = Some(e);
                            repintar();
                        }
                        anterior = linha.clone();
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            })();
            let _ = r;
            v2.store(false, Ordering::SeqCst);
            repintar();
        })
        .expect("thread ipc");
    Cliente { estado, vivo, tx }
}
