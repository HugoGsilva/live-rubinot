//! Arquivos do app: config e token. No Windows ficam em %APPDATA%\LiveRubinot e o token é
//! criptografado com a DPAPI (só a sua conta do Windows consegue ler). Na VPS: $DATA_DIR ou ./data.
use crate::twitch::Token;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::path::PathBuf;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub reforco: bool,
    /// Vale o que está no registro do Windows (lido ao abrir)
    #[serde(default)]
    pub iniciar_com_windows: bool,
}

pub fn pasta() -> PathBuf {
    if let Ok(d) = std::env::var("DATA_DIR") {
        return d.into();
    }
    #[cfg(windows)]
    if let Ok(a) = std::env::var("APPDATA") {
        return PathBuf::from(a).join("LiveRubinot");
    }
    PathBuf::from("data")
}

fn gravar(nome: &str, dados: &[u8]) {
    let dir = pasta();
    let _ = fs::create_dir_all(&dir);
    let caminho = dir.join(nome);
    let _ = fs::write(&caminho, dados);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&caminho, fs::Permissions::from_mode(0o600));
    }
}

/// Registro em disco (log.txt; acima de 1 MB vira log.old.txt), para saber o que houve depois
pub fn anexar_log(linha: &str) {
    let dir = pasta();
    let caminho = dir.join("log.txt");
    if fs::metadata(&caminho).is_ok_and(|m| m.len() > 1_048_576) {
        let _ = fs::rename(&caminho, dir.join("log.old.txt"));
    }
    let _ = fs::create_dir_all(&dir);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&caminho) {
        let _ = writeln!(f, "{linha}");
    }
}

pub fn carregar_config() -> Config {
    let mut c: Config = fs::read(pasta().join("config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    c.iniciar_com_windows = iniciar_com_windows_ativo();
    if std::env::var("REFORCO").is_ok_and(|v| v == "1") {
        c.reforco = true;
    }
    c
}

pub fn salvar_config(c: &Config) {
    if let Ok(b) = serde_json::to_vec_pretty(c) {
        gravar("config.json", &b);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Perfil {
    Um,
    Dois,
}

impl Perfil {
    pub const TODOS: [Perfil; 2] = [Perfil::Um, Perfil::Dois];

    pub fn indice(self) -> usize {
        self as usize
    }

    pub fn numero(self) -> usize {
        self.indice() + 1
    }

    fn arquivo(self) -> &'static str {
        match self {
            Self::Um => "token.dat", // Compatibilidade com instalações anteriores
            Self::Dois => "token-2.dat",
        }
    }
}

pub struct Credencial {
    caminho: PathBuf,
}

impl Credencial {
    pub fn nova(dir: &Path, perfil: Perfil) -> Self {
        Self { caminho: dir.join(perfil.arquivo()) }
    }

    pub fn carregar(&self) -> io::Result<Option<Token>> {
        let b = match fs::read(&self.caminho) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let dados = desproteger(&b).ok_or_else(|| io::Error::other("não foi possível abrir a credencial"))?;
        Ok(Some(serde_json::from_slice(&dados)?))
    }

    pub fn salvar(&self, token: &Token) -> io::Result<()> {
        let dados = proteger(&serde_json::to_vec(token)?).ok_or_else(|| io::Error::other("falha ao proteger credencial"))?;
        fs::create_dir_all(self.caminho.parent().unwrap())?;
        let tmp = self.caminho.with_extension(format!("{}.tmp", crate::twitch::hex(8)));
        let mut opcoes = fs::OpenOptions::new();
        opcoes.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opcoes.mode(0o600);
        }
        let mut arquivo = opcoes.open(&tmp)?;
        let resultado = (|| {
            arquivo.write_all(&dados)?;
            arquivo.sync_all()?;
            drop(arquivo);
            fs::rename(&tmp, &self.caminho)
        })();
        if resultado.is_err() {
            let _ = fs::remove_file(tmp);
        }
        resultado
    }

    pub fn apagar(&self) -> io::Result<()> {
        match fs::remove_file(&self.caminho) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            resultado => resultado,
        }
    }
}

#[cfg(windows)]
fn proteger(d: &[u8]) -> Option<Vec<u8>> {
    dpapi::chamar(d, true)
}
#[cfg(windows)]
fn desproteger(d: &[u8]) -> Option<Vec<u8>> {
    dpapi::chamar(d, false)
}
#[cfg(not(windows))]
fn proteger(d: &[u8]) -> Option<Vec<u8>> {
    Some(d.to_vec())
}
#[cfg(not(windows))]
fn desproteger(d: &[u8]) -> Option<Vec<u8>> {
    Some(d.to_vec())
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::{HLOCAL, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

    pub fn chamar(d: &[u8], proteger: bool) -> Option<Vec<u8>> {
        let entrada = CRYPT_INTEGER_BLOB { cbData: d.len() as u32, pbData: d.as_ptr() as *mut u8 };
        let mut saida = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: ponteiros válidos durante a chamada; a saída é liberada com LocalFree
        unsafe {
            let ok = if proteger {
                CryptProtectData(
                    &entrada,
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut saida,
                )
            } else {
                CryptUnprotectData(
                    &entrada,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut saida,
                )
            };
            if ok == 0 || saida.pbData.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(saida.pbData, saida.cbData as usize).to_vec();
            LocalFree(saida.pbData as HLOCAL);
            Some(v)
        }
    }
}

#[cfg(windows)]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const VALOR: &str = "LiveRubinot";

#[cfg(windows)]
pub fn iniciar_com_windows(ligar: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    iniciar_com_windows_em(&exe, ligar)
}

#[cfg(windows)]
pub fn iniciar_com_windows_em(exe: &std::path::Path, ligar: bool) -> Result<(), String> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(RUN).map_err(|e| e.to_string())?;
    if ligar {
        k.set_value(VALOR, &format!("\"{}\" --minimizado", exe.display())).map_err(|e| e.to_string())
    } else {
        let _ = k.delete_value(VALOR);
        Ok(())
    }
}

#[cfg(windows)]
fn iniciar_com_windows_ativo() -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN).and_then(|k| k.get_value::<String, _>(VALOR)).is_ok()
}

#[cfg(not(windows))]
pub fn iniciar_com_windows(_: bool) -> Result<(), String> {
    Err("só existe no Windows".into())
}

#[cfg(not(windows))]
fn iniciar_com_windows_ativo() -> bool {
    false
}
