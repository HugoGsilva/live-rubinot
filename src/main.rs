// Sem janela de console no .exe de release com tela
#![cfg_attr(all(windows, feature = "gui", not(debug_assertions)), windows_subsystem = "windows")]

mod irc;
mod motor;
mod store;
mod twitch;
mod util;
#[cfg(all(feature = "gui", windows))]
mod atualizar;
#[cfg(all(feature = "gui", windows))]
mod bandeja;
#[cfg(all(feature = "gui", windows))]
mod gui;
#[cfg(all(feature = "gui", windows))]
mod instalar;
#[cfg(all(feature = "gui", windows))]
mod ipc;

// Modos:
//   (sem argumentos)  processo de fundo: motor + ícone perto do relógio; abre a janela
//   --minimizado      igual, sem abrir a janela (usado ao iniciar com o Windows)
//   --janela P S      só a janela, ligada ao processo de fundo pela porta P com o segredo S
//   --terminal        sem tela, log no terminal (VPS/Docker)
//   --desinstalar     remove tudo (chamado por Configurações → Aplicativos)
//   --esperar PID     versão recém-atualizada: espera a antiga (PID) fechar antes de assumir
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    #[cfg(all(feature = "gui", windows))]
    if let Some(i) = args.iter().position(|a| a == "--janela") {
        let porta = args.get(i + 1).and_then(|p| p.parse().ok()).unwrap_or(0);
        let segredo = args.get(i + 2).cloned().unwrap_or_default();
        if let Err(e) = gui::rodar(porta, segredo) {
            eprintln!("erro na janela: {e}");
        }
        return;
    }

    let terminal = !cfg!(all(feature = "gui", windows)) || args.iter().any(|a| a == "--terminal");

    #[cfg(all(feature = "gui", windows))]
    if !terminal {
        if args.iter().any(|a| a == "--desinstalar") {
            instalar::desinstalar();
            return;
        }
        if let Some(pid) = args.iter().position(|a| a == "--esperar").and_then(|i| args.get(i + 1)?.parse::<u32>().ok()) {
            util::esperar_processo(pid, std::time::Duration::from_secs(30));
            instalar::pos_atualizacao();
        }
        // Aberto fora da pasta de instalação (ex.: Downloads): instala, abre a cópia instalada e sai
        if instalar::instalar_se_preciso() {
            return;
        }
    }

    // Já aberto? Pede para a outra cópia mostrar a janela e sai
    #[cfg(windows)]
    let Some(pedido) = util::instancia::primeira() else { return };

    let motor = motor::Motor::iniciar(terminal);

    #[cfg(all(feature = "gui", windows))]
    if !terminal {
        bandeja::rodar(motor, args.iter().any(|a| a == "--minimizado"), pedido);
        return;
    }

    #[cfg(all(windows, not(feature = "gui")))]
    let _ = pedido;
    let _ = motor;
    loop {
        std::thread::park();
    }
}
