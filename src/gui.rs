//! A janela (egui, sem navegador embutido). Roda num processo próprio, aberto pelo processo de
//! fundo: fechar a janela encerra este processo e libera toda a memória do driver de vídeo.
use crate::ipc::{self, Cliente};
use crate::motor::{Atualizacao, Chat, Cmd, Estado, EstadoConta, Fase};
use crate::store::Perfil;
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke, Vec2};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const FUNDO: Color32 = Color32::from_rgb(13, 15, 20);
const CARTAO: Color32 = Color32::from_rgb(23, 26, 33);
const BORDA: Color32 = Color32::from_rgb(38, 43, 54);
const TEXTO: Color32 = Color32::from_rgb(232, 234, 240);
const SUAVE: Color32 = Color32::from_rgb(139, 146, 162);
const VERDE: Color32 = Color32::from_rgb(46, 204, 113);
const AMARELO: Color32 = Color32::from_rgb(241, 196, 15);
const VERMELHO: Color32 = Color32::from_rgb(235, 87, 87);
const ROXO: Color32 = Color32::from_rgb(145, 70, 255);
use crate::bandeja::RUBI;

pub fn rodar(porta: u16, segredo: String) -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Live RubinOT")
            .with_inner_size([416.0, 680.0])
            .with_min_inner_size([340.0, 480.0])
            .with_icon(egui::IconData { rgba: crate::bandeja::icone(64, RUBI, false), width: 64, height: 64 }),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "Live RubinOT",
        opts,
        Box::new(move |cc| {
            estilo(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            let cliente = ipc::conectar(porta, segredo, move || ctx.request_repaint());
            Ok(Box::new(App { cliente, foco: None, codigo_aberto: None, copiado_em: None }))
        }),
    )
}

struct App {
    cliente: Cliente,
    foco: Option<u64>,
    codigo_aberto: Option<String>,
    copiado_em: Option<Instant>,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.cliente.vivo.load(Ordering::SeqCst) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let Some(e) = self.cliente.estado.lock().unwrap().clone() else {
            egui::CentralPanel::default().frame(egui::Frame::new().fill(FUNDO).inner_margin(18)).show(ui, |ui| {
                cabecalho(ui);
                ui.add_space(12.0);
                carregando(ui, "Abrindo…");
            });
            return;
        };
        // Pedido para vir para a frente (clique no ícone com a janela já aberta)
        if self.foco.is_some_and(|f| f != e.foco) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        self.foco = Some(e.foco);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(FUNDO).inner_margin(18)).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                cabecalho(ui);
                versao(ui, &e.atualizacao, &self.cliente);
                ui.add_space(8.0);
                let ocupado = e.contas.iter().any(|c| c.autorizando() || c.fase == Fase::Iniciando);
                for p in Perfil::TODOS {
                    let c = &e.contas[p.indice()];
                    ui.push_id(p, |ui| {
                        cartao(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("CONTA {}", p.numero())).size(11.5).strong().color(SUAVE));
                                if let Some(conta) = &c.conta {
                                    ui.label(RichText::new(format!("@{}", conta.login)).strong());
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("Sair").on_hover_text("Sair apenas desta conta").clicked() {
                                            self.cliente.enviar(Cmd::Sair(p));
                                        }
                                    });
                                }
                            });
                            if let Some(msg) = &c.aviso {
                                ui.label(RichText::new(msg).color(AMARELO).size(12.5));
                            }
                            match &c.fase {
                                Fase::Iniciando => {
                                    ui.label("Verificando login…");
                                }
                                Fase::Deslogado => {
                                    let texto = if p == Perfil::Um { "Entrar com a Twitch" } else { "Adicionar segunda conta" };
                                    if p == Perfil::Um {
                                        ui.label(RichText::new("Use a Twitch vinculada à sua conta do RubinOT.").color(SUAVE));
                                    }
                                    ui.add_enabled_ui(!ocupado, |ui| {
                                        if botao_grande(ui, texto, ROXO) {
                                            self.cliente.enviar(Cmd::Entrar(p));
                                        }
                                    });
                                }
                                Fase::Autorizando => {
                                    ui.spinner();
                                    ui.label("Solicitando código…");
                                }
                                Fase::Cancelando => {
                                    ui.label("Cancelando login…");
                                }
                                Fase::AguardandoCodigo { codigo, uri } => self.codigo(ui, p, codigo, uri),
                                Fase::Rodando => status_conta(ui, c, p, &self.cliente),
                                Fase::SemConexao(msg) => {
                                    ui.label(RichText::new("Sem conexão. Nova tentativa em 30 s.").color(VERMELHO));
                                    ui.label(RichText::new(msg).size(11.0).color(SUAVE));
                                }
                            }
                        });
                    });
                }
                self.opcoes(ui, &e);
                ui.add_space(10.0);
                rodape(ui, &e);
            });
        });
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

/// Fontes do Windows: Segoe UI no texto e Segoe UI Symbol para ⚠, ✔, 👑 etc. dos títulos das lives
fn fontes(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    let mut f = FontDefinitions::default();
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
    let ler = |nome: &str| std::fs::read(std::path::Path::new(&dir).join("Fonts").join(nome)).ok();
    if let Some(b) = ler("segoeui.ttf") {
        f.font_data.insert("segoe".into(), std::sync::Arc::new(FontData::from_owned(b)));
        f.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    if let Some(b) = ler("seguisym.ttf") {
        f.font_data.insert("simbolos".into(), std::sync::Arc::new(FontData::from_owned(b)));
        for fam in [FontFamily::Proportional, FontFamily::Monospace] {
            f.families.entry(fam).or_default().push("simbolos".into());
        }
    }
    ctx.set_fonts(f);
}

fn estilo(ctx: &egui::Context) {
    fontes(ctx);
    let mut v = egui::Visuals::dark();
    v.panel_fill = FUNDO;
    v.window_fill = FUNDO;
    v.extreme_bg_color = Color32::from_rgb(9, 11, 15);
    v.override_text_color = Some(TEXTO);
    v.selection.bg_fill = ROXO;
    v.hyperlink_color = Color32::from_rgb(180, 140, 255);
    for (w, cor) in [
        (&mut v.widgets.inactive, Color32::from_rgb(34, 38, 48)),
        (&mut v.widgets.hovered, Color32::from_rgb(46, 51, 64)),
        (&mut v.widgets.active, Color32::from_rgb(56, 62, 78)),
    ] {
        w.bg_fill = cor;
        w.weak_bg_fill = cor;
        w.corner_radius = CornerRadius::same(8);
        w.bg_stroke = Stroke::NONE;
    }
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.button_padding = Vec2::new(14.0, 8.0);
        use egui::{FontFamily, FontId, TextStyle};
        s.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
        ]
        .into();
    });
}

fn cartao(ui: &mut egui::Ui, conteudo: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(CARTAO).stroke(Stroke::new(1.0, BORDA)).corner_radius(12).inner_margin(16).show(ui, |ui| {
        ui.set_width(ui.available_width());
        conteudo(ui);
    });
    ui.add_space(10.0);
}

fn bolinha(ui: &mut egui::Ui, cor: Color32, pulsar: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), egui::Sense::hover());
    let c = rect.center();
    if pulsar {
        let t = ui.input(|i| i.time);
        let f = ((t * 2.0).sin() * 0.5 + 0.5) as f32;
        ui.painter().circle_filled(c, 5.0 + 3.0 * f, cor.gamma_multiply(0.25 * (1.0 - f)));
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
    ui.painter().circle_filled(c, 5.0, cor);
}

fn botao_grande(ui: &mut egui::Ui, texto: &str, cor: Color32) -> bool {
    let b = egui::Button::new(RichText::new(texto).size(16.0).strong().color(Color32::WHITE)).fill(cor).corner_radius(10);
    ui.add_sized([ui.available_width(), 44.0], b).clicked()
}

fn alternar(ui: &mut egui::Ui, ligado: &mut bool) -> egui::Response {
    let (rect, mut r) = ui.allocate_exact_size(Vec2::new(40.0, 22.0), egui::Sense::click());
    if r.clicked() {
        *ligado = !*ligado;
        r.mark_changed();
    }
    let t = ui.ctx().animate_bool(r.id, *ligado);
    let mistura = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
    let fundo = Color32::from_rgb(mistura(52, 46), mistura(58, 204), mistura(72, 113));
    ui.painter().rect_filled(rect, 11.0, fundo);
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), t);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 8.0, Color32::WHITE);
    r
}

fn cabecalho(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
        let p = ui.painter();
        p.circle_filled(rect.center(), 15.0, Color32::from_rgb(RUBI[0], RUBI[1], RUBI[2]));
        let c = rect.center();
        p.add(egui::Shape::convex_polygon(
            vec![c + Vec2::new(-4.0, -7.0), c + Vec2::new(-4.0, 7.0), c + Vec2::new(7.0, 0.0)],
            Color32::WHITE,
            Stroke::NONE,
        ));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(RichText::new("Live RubinOT").size(20.0).strong());
            ui.label(RichText::new("Até duas contas Twitch em segundo plano").size(12.0).color(SUAVE));
        });
    });
}

fn carregando(ui: &mut egui::Ui, texto: &str) {
    cartao(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(texto);
        });
    });
}

impl App {
    fn codigo(&mut self, ui: &mut egui::Ui, perfil: Perfil, codigo: &str, uri: &str) {
        if self.codigo_aberto.as_deref() != Some(codigo) {
            self.codigo_aberto = Some(codigo.to_string());
            self.copiado_em = None;
            if perfil == Perfil::Um {
                crate::util::abrir_url(uri);
            }
        }
        let ajuda = if perfil == Perfil::Dois {
            "Confira se está na outra conta Twitch. Você pode copiar o link e abri-lo em outro perfil do navegador."
        } else {
            "Confirme o usuário e o código no site da Twitch antes de ativar."
        };
        ui.label(RichText::new(ajuda).color(SUAVE));
        ui.vertical_centered(|ui| {
            if ui
                .add(egui::Label::new(RichText::new(codigo).monospace().size(27.0).strong()).sense(egui::Sense::click()))
                .on_hover_text("Copiar código")
                .clicked()
            {
                ui.ctx().copy_text(codigo.to_owned());
                self.copiado_em = Some(Instant::now());
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Abrir Twitch").clicked() {
                crate::util::abrir_url(uri);
            }
            if ui.button("Copiar link").clicked() {
                ui.ctx().copy_text(uri.to_owned());
                self.copiado_em = Some(Instant::now());
            }
            if ui.small_button("Cancelar").clicked() {
                self.cliente.enviar(Cmd::Cancelar(perfil));
            }
        });
        ui.horizontal(|ui| {
            ui.spinner();
            if self.copiado_em.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
                ui.label(RichText::new("Copiado ✔").color(VERDE));
            } else {
                ui.label(RichText::new("Aguardando autorização…").color(SUAVE));
            }
        });
    }

    fn opcoes(&self, ui: &mut egui::Ui, e: &Estado) {
        if e.contas.iter().any(|c| c.fase == Fase::Rodando) {
            ui.label(
                RichText::new("Estimativa por conta a cada 5 min de chat. Confira o saldo na Live Store com o personagem online.")
                    .size(12.0)
                    .color(AMARELO),
            );
            ui.add_space(4.0);
        }
        cartao(ui, |ui| {
            if e.contas[0].fase == Fase::Rodando {
                let mut reforco = e.cfg.reforco;
                linha_opcao(
                    ui,
                    &mut reforco,
                    "Modo reforço · Conta 1",
                    "Simula o player sem baixar vídeo. A conta 2 usa apenas o chat.",
                    |b| self.cliente.enviar(Cmd::Reforco(b)),
                );
                if e.cfg.reforco {
                    let c = &e.contas[0];
                    ui.label(
                        RichText::new(format!("player: {} ok · minuto assistido: {} ok", c.player_ok, c.minuto_ok)).size(11.0).color(SUAVE),
                    );
                }
                ui.separator();
            }
            let mut iniciar = e.cfg.iniciar_com_windows;
            linha_opcao(ui, &mut iniciar, "Iniciar com o Windows", "Restaura as contas salvas em segundo plano.", |b| {
                self.cliente.enviar(Cmd::IniciarComWindows(b))
            });
        });
    }
}

fn status_conta(ui: &mut egui::Ui, c: &EstadoConta, perfil: Perfil, cliente: &Cliente) {
    let (cor, titulo) = match (&c.live, &c.chat) {
        (_, Chat::LoginRecusado) => (VERMELHO, "Login recusado. Entre novamente."),
        (_, _) if c.contando() => (VERDE, "Chat conectado"),
        (Some(_), Chat::Reconectando) => (AMARELO, "Reconectando ao chat…"),
        (Some(_), _) => (AMARELO, "Entrando no chat…"),
        (None, _) => (AMARELO, "Buscando live com !rubinot…"),
    };
    ui.horizontal(|ui| {
        bolinha(ui, cor, cor == VERDE);
        ui.label(RichText::new(titulo).strong());
    });
    if let Some(l) = &c.live {
        ui.horizontal_wrapped(|ui| {
            if c.canais.len() > 1 {
                egui::ComboBox::from_id_salt("canal")
                    .selected_text(format!("#{}", l.login))
                    .show_ui(ui, |ui| {
                        for nome in &c.canais {
                            if ui.selectable_label(*nome == l.login, format!("#{nome}")).clicked() {
                                cliente.enviar(Cmd::Trocar(perfil, nome.clone()));
                            }
                        }
                    })
                    .response
                    .on_hover_text("Trocar live nesta conta");
            } else {
                ui.label(format!("#{}", l.login));
            }
            ui.label(RichText::new(format!("{} espectadores", milhar(l.viewers))).size(12.0).color(SUAVE)).on_hover_text(&l.titulo);
        });
    }
    ui.columns(2, |col| {
        col[0].label(RichText::new("Tempo no chat").size(12.0).color(SUAVE));
        col[0].label(RichText::new(duracao(c.segundos)).size(20.0).strong());
        col[1].label(RichText::new("Coins estimadas").size(12.0).color(SUAVE));
        col[1].label(RichText::new(format!("~{}", (c.segundos / 300.0) as u64 * 10)).size(20.0).strong());
    });
}

fn linha_opcao(ui: &mut egui::Ui, valor: &mut bool, titulo: &str, ajuda: &str, mudar: impl FnOnce(bool)) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(ui.available_width() - 52.0);
            ui.label(RichText::new(titulo).strong());
            ui.label(RichText::new(ajuda).size(11.5).color(SUAVE));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if alternar(ui, valor).changed() {
                mudar(*valor);
            }
        });
    });
}

fn versao(ui: &mut egui::Ui, a: &Atualizacao, cliente: &Cliente) {
    let (cor, texto) = match a {
        Atualizacao::Indisponivel | Atualizacao::Parada => (SUAVE, String::new()),
        Atualizacao::Procurando => (SUAVE, "Procurando…".into()),
        Atualizacao::Baixando(v) => (AMARELO, format!("Baixando a v{v}. O app vai reiniciar.")),
        Atualizacao::EmDia(hora) => (VERDE, format!("É a mais recente (visto às {hora})")),
        Atualizacao::Falhou => (VERMELHO, "Não deu certo. Tente de novo.".into()),
    };
    let ocupado = matches!(a, Atualizacao::Indisponivel | Atualizacao::Procurando | Atualizacao::Baixando(_));
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(ui.available_width() - 176.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(concat!("Versão ", env!("CARGO_PKG_VERSION"))).size(12.0).color(SUAVE));
            if !texto.is_empty() {
                ui.label(RichText::new(texto).size(11.5).color(cor));
            }
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let r = ui.add_enabled(!ocupado, egui::Button::new("Procurar atualização"));
            if r.on_disabled_hover_text(match a {
                Atualizacao::Indisponivel => "Só a cópia instalada se atualiza",
                _ => "Aguarde",
            })
            .clicked()
            {
                cliente.enviar(Cmd::ProcurarAtualizacao);
            }
        });
    });
}

fn rodape(ui: &mut egui::Ui, e: &Estado) {
    egui::CollapsingHeader::new(RichText::new("Registro").color(SUAVE)).show(ui, |ui| {
        egui::ScrollArea::vertical().max_height(150.0).stick_to_bottom(true).show(ui, |ui| {
            for l in &e.log {
                ui.label(RichText::new(l).monospace().size(11.0).color(SUAVE));
            }
        });
    });
    if ui.small_button("Abrir pasta do log").on_hover_text("Abre a pasta com o log.txt para enviar a quem ajuda com o app").clicked() {
        abrir_pasta_do_log();
    }
    ui.add_space(4.0);
    let ram = e.ram_mb.map_or(String::new(), |m| format!(" · em segundo plano: {m} MB de RAM"));
    ui.label(
        RichText::new(format!(
            "Fechar a janela não desliga: o app segue no ícone perto do relógio (para sair: botão direito no ícone, Sair). v{}{ram}",
            env!("CARGO_PKG_VERSION")
        ))
        .size(11.0)
        .color(SUAVE),
    );
}

/// Explorer com o log.txt já selecionado (ou só a pasta, se o log ainda não existir)
fn abrir_pasta_do_log() {
    use std::os::windows::process::CommandExt;
    let pasta = crate::store::pasta();
    let log = pasta.join("log.txt");
    let mut c = std::process::Command::new("explorer");
    if log.exists() {
        // O explorer exige o /select, colado ao caminho entre aspas: por isso raw_arg
        c.raw_arg(format!("/select,\"{}\"", log.display()));
    } else {
        let _ = std::fs::create_dir_all(&pasta);
        c.arg(&pasta);
    }
    let _ = c.spawn();
}

fn duracao(s: f64) -> String {
    let s = s as u64;
    match (s / 3600, s % 3600 / 60) {
        (0, 0) => format!("{s} s"),
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m:02} min"),
    }
}

fn milhar(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}
