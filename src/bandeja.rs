//! Processo de fundo no Windows: motor + ícone perto do relógio, sem GPU e sem janela.
//! A janela é aberta como outro processo (`--janela`) e some por inteiro ao ser fechada.
use crate::motor::{Estado, Fase, Motor};
use crate::util::instancia::Pedido;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, SetTimer, TranslateMessage, WM_TIMER};

pub const RUBI: [u8; 3] = [214, 40, 72];
const CINZA: [u8; 3] = [110, 116, 130];

/// Círculo com um "play" branco; `ativo` põe uma bolinha verde no canto
pub fn icone(n: u32, cor: [u8; 3], ativo: bool) -> Vec<u8> {
    let mut px = vec![0u8; (n * n * 4) as usize];
    let f = n as f32;
    let (c, r) = (f / 2.0, f / 2.0 - 0.5);
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = ((fx - c).powi(2) + (fy - c).powi(2)).sqrt();
            let alfa = (r - d + 0.5).clamp(0.0, 1.0);
            if alfa <= 0.0 {
                continue;
            }
            // Triângulo do play: base em u=0.40 (v de 0.30 a 0.70), ponta em (0.72, 0.50)
            let (u, v) = (fx / f, fy / f);
            let dentro = (0.40..=0.72).contains(&u) && (v - 0.5).abs() <= (0.72 - u) * 0.625;
            let mut rgb = if dentro { [255, 255, 255] } else { cor };
            if ativo {
                let (b, br) = (f * 0.78, f * 0.2);
                let db = ((fx - b).powi(2) + (fy - b).powi(2)).sqrt();
                if db <= br + 1.0 {
                    rgb = if db <= br { [46, 204, 113] } else { [255, 255, 255] };
                }
            }
            let i = ((y * n + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], (alfa * 255.0) as u8]);
        }
    }
    px
}

fn dica(e: &Estado) -> String {
    let ativas = e.contas.iter().filter(|c| c.fase != Fase::Deslogado).count();
    if ativas == 0 {
        return "Live RubinOT: entre com a Twitch".into();
    }
    let conectadas = e.contas.iter().filter(|c| c.contando()).count();
    let detalhes = e
        .contas
        .iter()
        .enumerate()
        .filter(|(_, c)| c.fase != Fase::Deslogado)
        .map(|(i, c)| {
            let situacao = match &c.fase {
                Fase::Rodando if c.contando() => format!("#{}", c.live.as_ref().unwrap().login),
                Fase::Rodando if c.live.is_none() => "procurando live".into(),
                Fase::Rodando => "sem chat".into(),
                Fase::SemConexao(_) => "sem conexão".into(),
                _ => "login".into(),
            };
            format!("{}: {}", i + 1, situacao)
        })
        .collect::<Vec<_>>()
        .join(" · ");
    format!("Live RubinOT: {conectadas} de {ativas} no chat · {detalhes}")
}

struct Janela {
    filho: Mutex<Option<Child>>,
    porta: u16,
    segredo: String,
    motor: Motor,
}

impl Janela {
    fn abrir(&self) {
        let mut f = self.filho.lock().unwrap();
        if let Some(c) = f.as_mut()
            && matches!(c.try_wait(), Ok(None))
        {
            self.motor.sh.pedir_foco();
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        *f = Command::new(exe).args(["--janela", &self.porta.to_string(), &self.segredo]).spawn().ok();
    }

    fn fechar(&self) {
        if let Some(mut c) = self.filho.lock().unwrap().take() {
            let _ = c.kill();
        }
    }
}

pub fn rodar(motor: Motor, minimizado: bool, pedido: Pedido) {
    let (porta, segredo) = crate::ipc::servidor(motor.clone()).expect("servidor local");
    let janela = Arc::new(Janela { filho: Mutex::new(None), porta, segredo, motor: motor.clone() });
    if !minimizado {
        janela.abrir();
    }
    let j = janela.clone();
    crate::util::instancia::escutar(pedido, move || j.abrir());
    let j = janela.clone();
    crate::util::instancia::escutar_sair(move || {
        j.fechar();
        std::process::exit(0);
    });
    // Só a cópia instalada se atualiza (rodando de outra pasta, ex.: target/, não mexe em nada)
    if crate::instalar::rodando_instalado() {
        let j = janela.clone();
        crate::atualizar::iniciar(motor.sh.clone(), move || {
            j.fechar();
            std::process::exit(0);
        });
    }

    let abrir = MenuItem::new("Abrir Live RubinOT", true, None);
    let sair = MenuItem::new("Sair", true, None);
    let menu = Menu::new();
    let _ = menu.append(&abrir);
    let _ = menu.append(&sair);
    let tray: Option<TrayIcon> = TrayIconBuilder::new()
        .with_icon(Icon::from_rgba(icone(32, CINZA, false), 32, 32).expect("ícone"))
        .with_tooltip("Live RubinOT")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .ok();

    let j = janela.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        if matches!(
            e,
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } | TrayIconEvent::DoubleClick { .. }
        ) {
            j.abrir();
        }
    }));
    let j = janela.clone();
    let (abrir_id, sair_id) = (abrir.id().clone(), sair.id().clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        if e.id == abrir_id {
            j.abrir();
        } else if e.id == sair_id {
            j.fechar();
            std::process::exit(0);
        }
    })));

    // Laço de mensagens do Windows (o ícone precisa dele) com um timer de 1 s para atualizar o ícone
    let mut ultimo: (bool, String) = (false, String::new());
    // SAFETY: chamadas Win32 padrão na thread principal; MSG zerada é válida
    unsafe {
        SetTimer(std::ptr::null_mut(), 0, 1000, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_TIMER
                && let Some(t) = &tray
            {
                let e = motor.sh.foto();
                let agora = (e.contas.iter().any(|c| c.contando()), dica(&e));
                if agora != ultimo {
                    let _ = t.set_tooltip(Some(&agora.1));
                    let cor = if agora.0 { RUBI } else { CINZA };
                    if let Ok(i) = Icon::from_rgba(icone(32, cor, agora.0), 32, 32) {
                        let _ = t.set_icon(Some(i));
                    }
                    ultimo = agora;
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
