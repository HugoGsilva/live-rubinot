//! Tudo o que fala com a Twitch por HTTP: login por código (app de TV), lista de lives com
//! !rubinot e o "modo reforço" (finge o player sem baixar vídeo e manda o minuto assistido).
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// App de TV da Twitch: é o client oficial que aceita login por código em twitch.tv/activate
const TV_ID: &str = "ue6666qo983tsx6so1t0vnawi233wa";
const TV_UA: &str = "Mozilla/5.0 (Linux; Android 7.1; Smart Box C1) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";
/// Site da Twitch: consultas públicas, sem login
const WEB_ID: &str = "kimne78kx3ncx6brgo4mv6wki5h1ko";
const WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36";
const PLAYBACK_HASH: &str = "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9";
const TIME: &str = "rubinot";
/// Onde os streamers do RubinOT transmitem (a Twitch não tem categoria própria do jogo)
const CATEGORIA: &str = "Tibia";
/// Escolha automática quando estiverem ao vivo com !rubinot, em ordem: o primeiro é o canal com pontos em dobro no jogo
pub const PREFERIDOS: [&str; 2] = ["rubini", "paulynhatv"];

#[derive(Clone, Serialize, Deserialize)]
pub struct Token {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Conta {
    pub login: String,
    pub user_id: String,
}

pub struct Dispositivo {
    pub device_code: String,
    pub user_code: String,
    pub uri: String,
    pub intervalo: u64,
    pub expira_em: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Live {
    pub login: String,
    pub channel_id: String,
    pub broadcast_id: String,
    pub titulo: String,
    pub viewers: u64,
    pub game_id: String,
    pub game: String,
}

pub enum Validacao {
    Valido(Conta),
    Invalido,
}

#[derive(Default)]
pub struct Hls {
    playlist: Option<String>,
    desde: Option<Instant>,
}

pub struct Twitch {
    agent: ureq::Agent,
    device_id: String,
    session_id: String,
}

pub fn hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    let _ = getrandom::fill(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn curto(t: &str) -> String {
    t.chars().take(200).collect()
}

fn token_de(v: &Value) -> Token {
    Token { access_token: s(&v["access_token"]), refresh_token: v["refresh_token"].as_str().map(String::from) }
}

fn live_de(n: &Value) -> Option<Live> {
    n["stream"].as_object()?;
    let titulo = n["broadcastSettings"]["title"].as_str().unwrap_or_default();
    if !titulo.to_lowercase().contains("!rubinot") {
        return None;
    }
    Some(Live {
        login: s(&n["login"]),
        channel_id: s(&n["id"]),
        broadcast_id: s(&n["stream"]["id"]),
        titulo: titulo.to_string(),
        viewers: n["stream"]["viewersCount"].as_u64().unwrap_or(0),
        game_id: s(&n["stream"]["game"]["id"]),
        game: s(&n["stream"]["game"]["name"]),
    })
}

/// O time vem primeiro (a escolha automática usa o topo se os PREFERIDOS estiverem fora); cada grupo vai
/// da maior para a menor
fn lives_de(v: &Value) -> Result<(Vec<Live>, Option<String>), String> {
    let d = &v["data"];
    let erro = v.get("errors").map(|e| format!("GQL: {}", curto(&e.to_string())));
    if let Some(e) = &erro
        && d["team"].is_null()
    {
        return Err(e.clone());
    }
    let extrair = |lista: &Value, caminho: &str| -> Vec<Live> {
        lista.as_array().into_iter().flatten().filter_map(|n| live_de(n.pointer(caminho)?)).collect()
    };
    let time = extrair(&d["team"]["members"]["edges"], "/node");
    let mut outras = extrair(&d["game"]["streams"]["edges"], "/node/broadcaster");
    outras.extend(extrair(&d["users"], ""));
    let mut lives: Vec<Live> = Vec::new();
    for mut grupo in [time, outras] {
        grupo.sort_by_key(|l| std::cmp::Reverse(l.viewers));
        for l in grupo {
            if lives.iter().all(|x| x.login != l.login) {
                lives.push(l);
            }
        }
    }
    Ok((lives, erro))
}

impl Twitch {
    pub fn new() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent, device_id: hex(16), session_id: hex(8) }
    }

    fn form_tv(&self, url: &str, campos: &[(&str, &str)]) -> Result<(u16, Value), String> {
        let mut r = self
            .agent
            .post(url)
            .header("Client-Id", TV_ID)
            .header("User-Agent", TV_UA)
            .header("X-Device-Id", self.device_id.as_str())
            .header("Origin", "https://www.twitch.tv")
            .header("Referer", "https://www.twitch.tv/")
            .send_form(campos.iter().copied())
            .map_err(err)?;
        let status = r.status().as_u16();
        Ok((status, r.body_mut().read_json().unwrap_or(Value::Null)))
    }

    /// Ok(Invalido) = a Twitch recusou o token; Err = sem conexão (o token continua guardado)
    pub fn validar(&self, token: &str) -> Result<Validacao, String> {
        let mut r = self
            .agent
            .get("https://id.twitch.tv/oauth2/validate")
            .header("Authorization", format!("OAuth {token}"))
            .call()
            .map_err(err)?;
        match r.status().as_u16() {
            200 => {
                let v: Value = r.body_mut().read_json().map_err(err)?;
                Ok(Validacao::Valido(Conta { login: s(&v["login"]), user_id: s(&v["user_id"]) }))
            }
            401 => Ok(Validacao::Invalido),
            c => Err(format!("validação HTTP {c}")),
        }
    }

    pub fn iniciar_dispositivo(&self) -> Result<Dispositivo, String> {
        let (st, v) = self.form_tv("https://id.twitch.tv/oauth2/device", &[("client_id", TV_ID), ("scopes", "")])?;
        if st != 200 {
            return Err(format!("a Twitch recusou o login (HTTP {st}): {}", curto(&v.to_string())));
        }
        let user_code = s(&v["user_code"]);
        let mut uri = s(&v["verification_uri"]);
        // O app de TV recebe o link sem o código; com ?device-code= a página já abre preenchida
        if !uri.contains("device-code=") {
            uri = format!("{uri}{}device-code={user_code}", if uri.contains('?') { '&' } else { '?' });
        }
        Ok(Dispositivo {
            device_code: s(&v["device_code"]),
            user_code,
            uri,
            intervalo: v["interval"].as_u64().unwrap_or(5).max(1),
            expira_em: v["expires_in"].as_u64().unwrap_or(1800),
        })
    }

    /// Ok(None) = a pessoa ainda não digitou o código
    pub fn trocar_codigo(&self, device_code: &str) -> Result<Option<Token>, String> {
        let (st, v) = self.form_tv(
            "https://id.twitch.tv/oauth2/token",
            &[
                ("client_id", TV_ID),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ],
        )?;
        if st == 200 {
            return Ok(Some(token_de(&v)));
        }
        match v["message"].as_str().unwrap_or_default() {
            "authorization_pending" | "slow_down" => Ok(None),
            m => Err(if m.is_empty() { format!("HTTP {st}") } else { m.to_string() }),
        }
    }

    /// Ok(None) = refresh recusado (precisa logar de novo); Err = falha passageira (tenta de novo depois)
    pub fn renovar(&self, refresh: &str) -> Result<Option<Token>, String> {
        let (st, v) = self.form_tv(
            "https://id.twitch.tv/oauth2/token",
            &[("client_id", TV_ID), ("grant_type", "refresh_token"), ("refresh_token", refresh)],
        )?;
        match st {
            200 => Ok(Some(token_de(&v))),
            // A Twitch responde 400 "Invalid refresh token" quando a sessão acabou de verdade
            400 | 401 => Ok(None),
            // 429, 5xx etc.: não pode apagar o token por causa disso
            _ => Err(format!("renovar sessão HTTP {st}")),
        }
    }

    fn gql(&self, corpo: &Value, token: Option<&str>) -> Result<Value, String> {
        let (id, ua) = if token.is_some() { (TV_ID, TV_UA) } else { (WEB_ID, WEB_UA) };
        let mut req = self
            .agent
            .post("https://gql.twitch.tv/gql")
            .header("Client-Id", id)
            .header("User-Agent", ua)
            .header("X-Device-Id", self.device_id.as_str())
            .header("Client-Session-Id", self.session_id.as_str());
        if let Some(t) = token {
            req = req.header("Authorization", format!("OAuth {t}"));
        }
        let mut r = req.send_json(corpo).map_err(err)?;
        if !r.status().is_success() {
            return Err(format!("GQL HTTP {}", r.status().as_u16()));
        }
        r.body_mut().read_json().map_err(err)
    }

    /// Lives com !rubinot no título: as do time rubinot e as da categoria Tibia, porque muitos
    /// streamers do RubinOT não estão no time. `atuais` são os canais em uso; eles e os PREFERIDOS são buscados
    /// também pelo login, para não dependerem das 100 maiores. O segundo valor é um erro parcial.
    pub fn lives(&self, canal_fixo: Option<&str>, atuais: &[String]) -> Result<(Vec<Live>, Option<String>), String> {
        const CAMPOS: &str = "id login broadcastSettings{title} stream{id viewersCount game{id name}}";
        let logins: Vec<&str> = atuais.iter().map(String::as_str).chain(PREFERIDOS).collect();
        let q = match canal_fixo {
            Some(c) => format!("query{{users(logins:{}){{{CAMPOS}}}}}", json!([c])),
            None => format!(
                "query{{team(name:\"{TIME}\"){{members(first:100){{edges{{node{{{CAMPOS}}}}}}}}} \
                 game(name:\"{CATEGORIA}\"){{streams(first:100){{edges{{node{{broadcaster{{{CAMPOS}}}}}}}}}}} \
                 users(logins:{}){{{CAMPOS}}}}}",
                json!(logins)
            ),
        };
        lives_de(&self.gql(&json!({ "query": q }), None)?)
    }

    fn texto(&self, url: &str) -> Result<String, String> {
        let mut r = self.agent.get(url).header("User-Agent", WEB_UA).call().map_err(err)?;
        if !r.status().is_success() {
            return Err(format!("HTTP {}", r.status().as_u16()));
        }
        r.body_mut().with_config().limit(20 * 1024 * 1024).read_to_string().map_err(err)
    }

    /// Finge o player: pega a playlist da menor qualidade e faz HEAD no último segmento (nada de vídeo)
    pub fn hls_tick(&self, token: &str, live: &Live, hls: &mut Hls) -> Result<(), String> {
        let vencida = hls.desde.is_none_or(|d| d.elapsed() > Duration::from_secs(600));
        if hls.playlist.is_none() || vencida {
            let v = self.gql(
                &json!({
                    "operationName": "PlaybackAccessToken",
                    "variables": { "isLive": true, "isVod": false, "login": live.login, "platform": "web", "playerType": "site", "vodID": "" },
                    "extensions": { "persistedQuery": { "version": 1, "sha256Hash": PLAYBACK_HASH } }
                }),
                Some(token),
            )?;
            let t = &v["data"]["streamPlaybackAccessToken"];
            let (Some(valor), Some(sig)) = (t["value"].as_str(), t["signature"].as_str()) else {
                return Err(format!("sem token do player: {}", curto(&v.to_string())));
            };
            let p = (u32::from_str_radix(&hex(3), 16).unwrap_or(0) % 9_000_000) + 1_000_000;
            let mut r = self
                .agent
                .get(format!("https://usher.ttvnw.net/api/channel/hls/{}.m3u8", live.login).as_str())
                .query("sig", sig)
                .query("token", valor)
                .query("allow_source", "true")
                .query("p", p.to_string())
                .query("player_backend", "mediaplayer")
                .header("User-Agent", WEB_UA)
                .call()
                .map_err(err)?;
            let master = r.body_mut().read_to_string().map_err(err)?;
            if !master.contains("#EXTM3U") {
                return Err("a Twitch não devolveu a playlist".into());
            }
            let linhas: Vec<&str> = master.lines().collect();
            let mut menor: Option<(u64, &str)> = None;
            for (i, l) in linhas.iter().enumerate() {
                let Some(bw) = l.split("BANDWIDTH=").nth(1).and_then(|x| x.split(',').next()).and_then(|x| x.parse::<u64>().ok())
                else {
                    continue;
                };
                let url = linhas.get(i + 1).map(|u| u.trim()).unwrap_or_default();
                if url.is_empty() || l.contains("audio_only") || url.contains("audio_only") {
                    continue;
                }
                if menor.is_none_or(|(b, _)| bw < b) {
                    menor = Some((bw, url));
                }
            }
            let (_, url) = menor.ok_or("nenhuma qualidade de vídeo na playlist")?;
            hls.playlist = Some(url.to_string());
            hls.desde = Some(Instant::now());
        }
        let pl_url = hls.playlist.clone().unwrap_or_default();
        let pl = match self.texto(&pl_url) {
            Ok(t) => t,
            Err(e) => {
                hls.playlist = None;
                return Err(format!("playlist: {e}"));
            }
        };
        let ultimo = pl.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).last().ok_or("playlist sem segmentos")?;
        let seg = if ultimo.starts_with("http") {
            ultimo.to_string()
        } else {
            format!("{}{}", &pl_url[..pl_url.rfind('/').map_or(0, |i| i + 1)], ultimo)
        };
        let h = self.agent.head(seg.as_str()).header("User-Agent", WEB_UA).call().map_err(err)?;
        if !h.status().is_success() {
            return Err(format!("segmento HTTP {}", h.status().as_u16()));
        }
        Ok(())
    }

    /// Endereço do "spade" (estatística de quem assiste), tirado da página do canal como o site faz
    pub fn spade_url(&self, login: &str) -> String {
        fn achar(txt: &str) -> Option<String> {
            let baixo = txt.to_ascii_lowercase();
            for chave in ["\"spade_url\"", "\"spadeurl\""] {
                let Some(i) = baixo.find(chave) else { continue };
                let resto = txt[i + chave.len()..].trim_start_matches([':', ' ']);
                if let Some(r) = resto.strip_prefix('"').filter(|r| r.starts_with("https://")) {
                    return r.find('"').map(|fim| r[..fim].to_string());
                }
            }
            None
        }
        if let Ok(html) = self.texto(&format!("https://www.twitch.tv/{login}")) {
            if let Some(u) = achar(&html) {
                return u;
            }
            if let Some(i) = html.find("/config/settings.") {
                let ini = html[..i].rfind("src=\"").map(|x| x + 5);
                let fim = html[i..].find(".js\"").map(|x| i + x + 3);
                if let (Some(ini), Some(fim)) = (ini, fim)
                    && let Ok(js) = self.texto(&html[ini..fim])
                    && let Some(u) = achar(&js)
                {
                    return u;
                }
            }
        }
        "https://spade.twitch.tv/track".into()
    }

    pub fn spade(&self, url: &str, live: &Live, user_id: &str) -> Result<(), String> {
        let evento = json!([{
            "event": "minute-watched",
            "properties": {
                "broadcast_id": live.broadcast_id,
                "channel_id": live.channel_id,
                "channel": live.login,
                "client_time": crate::util::iso_utc(),
                "game": live.game,
                "game_id": live.game_id,
                "hidden": false,
                "is_live": true,
                "live": true,
                "logged_in": true,
                "minutes_logged": 1,
                "muted": false,
                "player": "site",
                "user_id": user_id.parse::<u64>().unwrap_or(0)
            }
        }]);
        let data = base64::engine::general_purpose::STANDARD.encode(evento.to_string());
        let r = self.agent.post(url).header("User-Agent", WEB_UA).send_form([("data", data.as_str())]).map_err(err)?;
        match r.status().as_u16() {
            200 | 204 => Ok(()),
            c => Err(format!("minuto assistido HTTP {c}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canal(login: &str, titulo: &str, viewers: u64) -> Value {
        json!({ "id": login, "login": login, "broadcastSettings": { "title": titulo },
            "stream": { "id": "1", "viewersCount": viewers, "game": { "id": "19619", "name": "Tibia" } } })
    }

    fn logins(v: &Value) -> Vec<String> {
        lives_de(v).unwrap().0.into_iter().map(|l| l.login).collect()
    }

    #[test]
    fn lista_inclui_quem_esta_fora_do_time_e_mantem_o_time_na_frente() {
        let offline = json!({ "id": "x", "login": "x", "broadcastSettings": { "title": "!rubinot" }, "stream": null });
        let v = json!({ "data": {
            "team": { "members": { "edges": [
                { "node": canal("time_menor", "!rubinot", 10) },
                { "node": canal("time_maior", "DROPS !RubinOT", 20) },
                { "node": canal("sem_comando", "RubinOT", 99) },
                { "node": offline },
            ] } },
            "game": { "streams": { "edges": [
                { "node": { "broadcaster": canal("fora", "RubinOT [+18] !RubinOT", 3786) } },
                { "node": { "broadcaster": canal("time_maior", "DROPS !RubinOT", 20) } },
                { "node": { "broadcaster": canal("outro_ot", "!discord", 5000) } },
                { "node": { "broadcaster": null } },
            ] } },
            "users": [canal("fora", "RubinOT [+18] !RubinOT", 3786), canal("em_uso", "!rubinot", 3), null],
        } });
        assert_eq!(logins(&v), ["time_maior", "time_menor", "fora", "em_uso"]);
    }

    #[test]
    fn falha_na_categoria_preserva_o_time_e_o_canal_em_uso() {
        let mut v = json!({
            "errors": [{ "message": "failed integrity check", "path": ["game", "streams"] }],
            "data": {
                "team": { "members": { "edges": [{ "node": canal("time", "!rubinot", 10) }] } },
                "game": { "streams": null },
                "users": [canal("em_uso", "!rubinot", 3)],
            }
        });
        assert_eq!(logins(&v), ["time", "em_uso"]);
        assert!(lives_de(&v).unwrap().1.is_some());
        v["data"]["team"] = Value::Null;
        assert!(lives_de(&v).is_err());
    }

    #[test]
    fn canal_fixo_usa_a_mesma_leitura() {
        assert_eq!(logins(&json!({ "data": { "users": [canal("fixo", "!rubinot", 1)] } })), ["fixo"]);
        assert!(logins(&json!({ "data": { "users": [null] } })).is_empty());
    }

    // Sem !rubinot no título não há Live Coins: nem o canal preferido entra na lista.
    #[test]
    fn canal_preferido_sem_o_comando_no_titulo_fica_fora() {
        let resposta = |titulo: &str| {
            json!({ "data": {
                "team": { "members": { "edges": [{ "node": canal("time", "!rubinot", 10) }] } },
                "game": { "streams": { "edges": [{ "node": { "broadcaster": canal(PREFERIDOS[0], titulo, 3786) } }] } },
                "users": [canal(PREFERIDOS[0], titulo, 3786)],
            } })
        };
        assert_eq!(logins(&resposta("Asterian - !RubinOT")), ["time", PREFERIDOS[0]]);
        for titulo in ["Asterian - RubinOT", "DROPS ON", ""] {
            assert_eq!(logins(&resposta(titulo)), ["time"], "{titulo}");
        }
    }

    // Consulta de verdade: cargo test -- --ignored --nocapture
    #[test]
    #[ignore = "usa a rede"]
    fn consulta_real() {
        let (lives, erro) = Twitch::new().lives(None, &["paulynhatv".into()]).unwrap();
        assert_eq!(erro, None);
        for l in &lives {
            println!("{} ({}) {}", l.login, l.viewers, l.titulo);
        }
        assert!(!lives.is_empty());
        Twitch::new().lives(Some("paulynhatv"), &[]).unwrap();
    }
}
