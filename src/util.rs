//! Pequenos utilitários: hora, RAM do processo, abrir link e instância única.
use std::time::{SystemTime, UNIX_EPOCH};

/// Data civil a partir de dias desde 1970-01-01 (algoritmo de Howard Hinnant)
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m as u32, d as u32)
}

pub fn iso_utc() -> String {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let (y, m, dia) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{dia:02}T{:02}:{:02}:{:02}.{:03}Z", s / 3600, s % 3600 / 60, s % 60, d.subsec_millis())
}

#[cfg(windows)]
pub fn agora_hms() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime só preenche a struct
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

#[cfg(not(windows))]
pub fn agora_hms() -> String {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() % 86_400;
    format!("{:02}:{:02}:{:02} UTC", s / 3600, s % 3600 / 60, s % 60)
}

/// Data de hoje (AAAA-MM-DD), para o log em disco
#[cfg(windows)]
pub fn hoje() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime só preenche a struct
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

#[cfg(not(windows))]
pub fn hoje() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let (y, m, d) = civil(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Pede ao Windows para não suspender o PC (a tela pode apagar normalmente). Vale para a thread
/// que chamou, então é sempre chamado da thread do motor.
#[cfg(windows)]
pub fn manter_acordado(ligar: bool) {
    use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    let flags = if ligar { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    // SAFETY: só muda o pedido de energia desta thread
    unsafe { SetThreadExecutionState(flags) };
}

#[cfg(not(windows))]
pub fn manter_acordado(_: bool) {}

/// SHA-256 em hexadecimal pela CNG do Windows (sem dependência a mais)
#[cfg(all(feature = "gui", windows))]
pub fn sha256_hex(dados: &[u8]) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider, BCryptHash, BCryptOpenAlgorithmProvider,
    };
    let mut saida = [0u8; 32];
    // SAFETY: ponteiros válidos durante as chamadas; o provedor é fechado antes de sair
    unsafe {
        let mut alg = std::ptr::null_mut();
        if BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, std::ptr::null(), 0) != 0 {
            return None;
        }
        let st = BCryptHash(alg, std::ptr::null(), 0, dados.as_ptr(), dados.len() as u32, saida.as_mut_ptr(), saida.len() as u32);
        BCryptCloseAlgorithmProvider(alg, 0);
        if st != 0 {
            return None;
        }
    }
    Some(saida.iter().map(|b| format!("{b:02x}")).collect())
}

/// Espera o processo `pid` terminar (no máximo `max`); usado depois de uma atualização
#[cfg(all(feature = "gui", windows))]
pub fn esperar_processo(pid: u32, max: std::time::Duration) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: handle conferido e fechado logo depois
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return;
        }
        WaitForSingleObject(h, max.as_millis().min(u32::MAX as u128) as u32);
        CloseHandle(h);
    }
}

/// Memória do processo (working set), como o Gerenciador de Tarefas mostra
#[cfg(windows)]
pub fn ram_mb() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: struct do tamanho informado, processo atual
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        (K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) != 0).then(|| c.WorkingSetSize as u64 / 1_048_576)
    }
}

#[cfg(not(windows))]
pub fn ram_mb() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let l = s.lines().find(|l| l.starts_with("VmRSS:"))?;
    l.split_whitespace().nth(1)?.parse::<u64>().ok().map(|kb| kb / 1024)
}

/// Abre o link no navegador padrão (ShellExecute: o explorer.exe se perde com "?" no link)
#[cfg(all(feature = "gui", windows))]
pub fn abrir_url(url: &str) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !url.starts_with("https://") {
        return;
    }
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (op, alvo) = (w("open"), w(url));
    // SAFETY: strings terminadas em zero e válidas durante a chamada
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), op.as_ptr(), alvo.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

/// Instância única no Windows. A primeira cria o evento; as seguintes só pedem para a primeira
/// mostrar a janela e saem. Devolve o evento para a primeira ficar escutando.
#[cfg(windows)]
pub mod instancia {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent};

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub struct Pedido(HANDLE);
    // SAFETY: um HANDLE de evento pode ser usado de qualquer thread
    unsafe impl Send for Pedido {}

    pub fn primeira() -> Option<Pedido> {
        let nome: Vec<u16> = "Local\\LiveRubinot_Mostrar\0".encode_utf16().collect();
        // SAFETY: nome terminado em zero; handle fechado se não for o primeiro
        unsafe {
            let h = CreateEventW(std::ptr::null(), 0, 0, nome.as_ptr());
            if h.is_null() {
                return Some(Pedido(h));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                SetEvent(h);
                CloseHandle(h);
                return None;
            }
            Some(Pedido(h))
        }
    }

    #[cfg(feature = "gui")]
    pub fn escutar(p: Pedido, mostrar: impl Fn() + Send + 'static) {
        if p.0.is_null() {
            return;
        }
        std::thread::Builder::new()
            .name("instancia".into())
            .spawn(move || {
                let p = p;
                loop {
                    use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
                    // SAFETY: handle válido enquanto o processo vive
                    unsafe { WaitForSingleObject(p.0, INFINITE) };
                    mostrar();
                }
            })
            .ok();
    }

    #[cfg(feature = "gui")]
    fn abrir_e_sinalizar(nome: &str) -> bool {
        use windows_sys::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW};
        let nome: Vec<u16> = nome.encode_utf16().chain(Some(0)).collect();
        // SAFETY: nome terminado em zero; handle fechado logo depois
        unsafe {
            let h = OpenEventW(EVENT_MODIFY_STATE, 0, nome.as_ptr());
            if h.is_null() {
                return false;
            }
            SetEvent(h);
            CloseHandle(h);
            true
        }
    }

    /// Se já existe uma cópia rodando, pede para ela mostrar a janela (sem criar o evento)
    #[cfg(feature = "gui")]
    pub fn sinalizar_se_rodando() -> bool {
        abrir_e_sinalizar("Local\\LiveRubinot_Mostrar")
    }

    /// Usado na desinstalação: fecha a cópia que estiver rodando
    #[cfg(feature = "gui")]
    pub fn pedir_para_sair() {
        abrir_e_sinalizar("Local\\LiveRubinot_Sair");
    }

    #[cfg(feature = "gui")]
    pub fn escutar_sair(sair: impl Fn() + Send + 'static) {
        let nome: Vec<u16> = "Local\\LiveRubinot_Sair\0".encode_utf16().collect();
        // SAFETY: nome terminado em zero
        let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, nome.as_ptr()) };
        if h.is_null() {
            return;
        }
        let p = Pedido(h);
        std::thread::Builder::new()
            .name("sair".into())
            .spawn(move || {
                let p = p;
                use windows_sys::Win32::System::Threading::{INFINITE, WaitForSingleObject};
                // SAFETY: handle válido enquanto o processo vive
                unsafe { WaitForSingleObject(p.0, INFINITE) };
                sair();
            })
            .ok();
    }
}

#[cfg(all(feature = "gui", windows))]
pub fn mensagem(titulo: &str, texto: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (t, m) = (w(titulo), w(texto));
    // SAFETY: strings terminadas em zero
    unsafe { MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONINFORMATION) };
}
