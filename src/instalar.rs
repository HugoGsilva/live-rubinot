//! Instalação sem instalador: na primeira vez que o .exe baixado é aberto, ele se copia para
//! %LOCALAPPDATA%\Programs\LiveRubinot, liga o "Iniciar com o Windows", cria o atalho no Menu
//! Iniciar e se registra em Configurações → Aplicativos (com desinstalação). Abrir de novo um .exe
//! baixado faz a mesma coisa, o que serve de atualização.
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

const DESINSTALAR: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LiveRubinot";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn pasta_programa() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var("LOCALAPPDATA").ok()?).join("Programs").join("LiveRubinot"))
}

pub fn exe_instalado() -> Option<PathBuf> {
    Some(pasta_programa()?.join("LiveRubinot.exe"))
}

fn atalho() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var("APPDATA").ok()?).join(r"Microsoft\Windows\Start Menu\Programs\Live RubinOT.lnk"))
}

fn mesmo_arquivo(a: &PathBuf, b: &PathBuf) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
        _ => false,
    }
}

/// Este processo é a cópia instalada (só ela se atualiza sozinha)
pub fn rodando_instalado() -> bool {
    match (std::env::current_exe(), exe_instalado()) {
        (Ok(atual), Some(destino)) => mesmo_arquivo(&atual, &destino),
        _ => false,
    }
}

/// Primeira coisa da versão nova depois de uma atualização: some com o .exe antigo e atualiza a
/// versão mostrada em Configurações → Aplicativos
pub fn pos_atualizacao() {
    let Some(destino) = exe_instalado() else { return };
    let _ = std::fs::remove_file(destino.with_extension("exe.old"));
    registrar(&destino);
}

/// true = este processo já fez o trabalho (instalou e abriu a cópia instalada) e deve sair
pub fn instalar_se_preciso() -> bool {
    let (Ok(atual), Some(destino)) = (std::env::current_exe(), exe_instalado()) else { return false };
    if mesmo_arquivo(&atual, &destino) {
        return false;
    }
    let Some(dir) = destino.parent() else { return false };
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    // Se uma cópia estiver rodando, pede para ela fechar e espera soltar o .exe (é a atualização manual)
    crate::util::instancia::pedir_para_sair();
    let mut copiou = false;
    for _ in 0..20 {
        if std::fs::copy(&atual, &destino).is_ok() {
            copiou = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    if !copiou {
        // Não deu para substituir: mostra a cópia que estiver aberta ou roda daqui mesmo
        return crate::util::instancia::sinalizar_se_rodando();
    }
    let _ = crate::store::iniciar_com_windows_em(&destino, true);
    registrar(&destino);
    criar_atalho(&destino);
    Command::new(&destino).spawn().is_ok()
}

fn registrar(exe: &PathBuf) {
    let Ok((k, _)) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(DESINSTALAR) else { return };
    let exe_s = exe.display().to_string();
    let tamanho_kb = std::fs::metadata(exe).map_or(0, |m| m.len() / 1024) as u32;
    let _ = k.set_value("DisplayName", &"Live RubinOT");
    let _ = k.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"));
    let _ = k.set_value("Publisher", &"Live RubinOT");
    let _ = k.set_value("DisplayIcon", &exe_s);
    let _ = k.set_value("InstallLocation", &exe.parent().map(|p| p.display().to_string()).unwrap_or_default());
    let _ = k.set_value("UninstallString", &format!("\"{exe_s}\" --desinstalar"));
    let _ = k.set_value("EstimatedSize", &tamanho_kb);
    let _ = k.set_value("NoModify", &1u32);
    let _ = k.set_value("NoRepair", &1u32);
}

fn criar_atalho(exe: &PathBuf) {
    let Some(lnk) = atalho() else { return };
    if let Ok(mut s) = mslnk::ShellLink::new(exe) {
        s.set_name(Some("Live RubinOT".into()));
        s.set_icon_location(Some(exe.display().to_string()));
        let _ = s.create_lnk(&lnk);
    }
}

/// `--desinstalar` (botão Desinstalar em Configurações → Aplicativos)
pub fn desinstalar() {
    crate::util::instancia::pedir_para_sair();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let _ = crate::store::iniciar_com_windows(false);
    let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(DESINSTALAR);
    if let Some(l) = atalho() {
        let _ = std::fs::remove_file(l);
    }
    // Token e configurações
    let _ = std::fs::remove_dir_all(crate::store::pasta());
    // A pasta do programa (com este .exe) só pode ser apagada depois que este processo sair
    if let Some(dir) = pasta_programa() {
        let _ = Command::new("cmd")
            .raw_arg(format!("/C ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display()))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    crate::util::mensagem("Live RubinOT", "O Live RubinOT foi removido deste computador.");
}
