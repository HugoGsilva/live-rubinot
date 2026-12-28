//! Atualização (Windows com tela, só a cópia instalada). A cada 6 h, ou pelo botão, lê o `versao.txt`
//! do último Release no GitHub ("0.3.0 <sha256 do .exe>"). Se for mais novo, baixa o .exe, confere o
//! SHA-256, troca o arquivo instalado (o .exe em uso pode ser renomeado, não sobrescrito) e abre a
//! versão nova, que espera esta fechar antes de assumir.
use crate::motor::{Atualizacao, Shared};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

const REPO: &str = "HugoGsilva/live-rubinot";
const EXE: &str = "LiveRubinot.exe";
const INTERVALO: Duration = Duration::from_secs(6 * 3600);

struct Nova {
    versao: String,
    sha256: String,
}

fn numeros(v: &str) -> Option<(u64, u64, u64)> {
    let mut p = v.trim().trim_start_matches('v').split('.').map(|x| x.parse::<u64>().ok());
    Some((p.next()??, p.next()??, p.next()??))
}

/// `sair` fecha a janela e encerra este processo (chamado depois de abrir a versão nova)
pub fn iniciar(sh: Arc<Shared>, sair: impl Fn() + Send + 'static) {
    std::thread::Builder::new()
        .name("atualizar".into())
        .spawn(move || {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(180)))
                .http_status_as_error(false)
                .user_agent(concat!("LiveRubinot/", env!("CARGO_PKG_VERSION")))
                .build()
                .into();
            sh.atualizacao(Atualizacao::Parada);
            // Deixa o app conectar primeiro
            let mut proxima = Instant::now() + Duration::from_secs(120);
            loop {
                let manual = sh.atualizacao_pedida();
                if !manual && Instant::now() < proxima {
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
                sh.atualizacao(Atualizacao::Procurando);
                let resultado = match verificar(&agent) {
                    Ok(Some(nova)) => {
                        sh.log(format!("atualizando para a v{}…", nova.versao));
                        sh.atualizacao(Atualizacao::Baixando(nova.versao.clone()));
                        match aplicar(&agent, &nova, manual) {
                            Ok(()) => {
                                sh.log("versão nova aberta; fechando esta");
                                sair();
                                return;
                            }
                            Err(e) => Err(format!("atualização: {e}")),
                        }
                    }
                    Ok(None) => Ok(()),
                    Err(e) => Err(format!("procurar atualização: {e}")),
                };
                sh.atualizacao(match resultado {
                    Ok(()) => Atualizacao::EmDia(crate::util::agora_hms()),
                    Err(e) => {
                        sh.log(e);
                        Atualizacao::Falhou
                    }
                });
                proxima = Instant::now() + INTERVALO;
            }
        })
        .ok();
}

fn verificar(agent: &ureq::Agent) -> Result<Option<Nova>, String> {
    let url = format!("https://github.com/{REPO}/releases/latest/download/versao.txt");
    let mut r = agent.get(url.as_str()).call().map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("HTTP {}", r.status().as_u16()));
    }
    let txt = r.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let mut partes = txt.split_whitespace();
    let (Some(versao), Some(sha256)) = (partes.next(), partes.next()) else {
        return Err("versao.txt inválido".into());
    };
    let (Some(nova), Some(atual)) = (numeros(versao), numeros(env!("CARGO_PKG_VERSION"))) else {
        return Err(format!("versão inválida: {versao}"));
    };
    if nova <= atual || sha256.len() != 64 {
        return Ok(None);
    }
    Ok(Some(Nova { versao: versao.trim_start_matches('v').to_string(), sha256: sha256.to_ascii_lowercase() }))
}

fn aplicar(agent: &ureq::Agent, nova: &Nova, mostrar: bool) -> Result<(), String> {
    let destino = crate::instalar::exe_instalado().ok_or("pasta de instalação desconhecida")?;
    let url = format!("https://github.com/{REPO}/releases/download/v{}/{EXE}", nova.versao);
    let mut r = agent.get(url.as_str()).call().map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("download HTTP {}", r.status().as_u16()));
    }
    let bytes = r.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"MZ") {
        return Err("o arquivo baixado não é um .exe".into());
    }
    if crate::util::sha256_hex(&bytes).as_deref() != Some(nova.sha256.as_str()) {
        return Err("o SHA-256 do arquivo baixado não confere; ignorado".into());
    }
    trocar(&destino, &bytes, mostrar)
}

/// LiveRubinot.exe → .exe.old, o novo no lugar e abre; se algo falhar, desfaz. `mostrar` reabre a
/// janela (quem clicou no botão está olhando para ela)
fn trocar(destino: &Path, bytes: &[u8], mostrar: bool) -> Result<(), String> {
    let novo = destino.with_extension("exe.new");
    let velho = destino.with_extension("exe.old");
    std::fs::write(&novo, bytes).map_err(|e| format!("gravar: {e}"))?;
    let _ = std::fs::remove_file(&velho);
    if let Err(e) = std::fs::rename(destino, &velho) {
        let _ = std::fs::remove_file(&novo);
        return Err(format!("renomear o .exe atual: {e}"));
    }
    if let Err(e) = std::fs::rename(&novo, destino) {
        let _ = std::fs::rename(&velho, destino);
        let _ = std::fs::remove_file(&novo);
        return Err(format!("colocar o .exe novo: {e}"));
    }
    let pid = std::process::id().to_string();
    let mut abrir = Command::new(destino);
    abrir.args(["--esperar", &pid]);
    if !mostrar {
        abrir.arg("--minimizado");
    }
    if let Err(e) = abrir.spawn() {
        let _ = std::fs::remove_file(destino);
        let _ = std::fs::rename(&velho, destino);
        return Err(format!("abrir a versão nova: {e}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lê o Release de verdade: cargo test -- --ignored
    #[test]
    #[ignore = "usa a rede"]
    fn versao_txt_do_release_e_legivel() {
        let agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        assert!(verificar(&agent).is_ok());
    }
}
