//! No Windows, embute no .exe o ícone do app (gerado aqui, o mesmo desenho do ícone do relógio)
//! e os dados de versão que aparecem em Propriedades e em Aplicativos.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app.ico");
        std::fs::write(&out, ico(&[16, 24, 32, 48, 64, 128])).expect("gravar ícone");
        let mut r = winresource::WindowsResource::new();
        r.set_icon(out.to_str().unwrap())
            .set("ProductName", "Live RubinOT")
            .set("FileDescription", "Live RubinOT")
            .set("CompanyName", "Live RubinOT")
            .set("LegalCopyright", "Live RubinOT");
        r.compile().expect("recursos do Windows");
    }
}

/// Círculo rubi com um "play" branco (igual a src/bandeja.rs), em RGBA
#[cfg(windows)]
fn desenho(n: u32) -> Vec<u8> {
    let mut px = vec![0u8; (n * n * 4) as usize];
    let f = n as f32;
    let (c, r) = (f / 2.0, f / 2.0 - 0.5);
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let alfa = (r - ((fx - c).powi(2) + (fy - c).powi(2)).sqrt() + 0.5).clamp(0.0, 1.0);
            if alfa <= 0.0 {
                continue;
            }
            let (u, v) = (fx / f, fy / f);
            let play = (0.40..=0.72).contains(&u) && (v - 0.5).abs() <= (0.72 - u) * 0.625;
            let rgb = if play { [255, 255, 255] } else { [214, 40, 72] };
            let i = ((y * n + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], (alfa * 255.0) as u8]);
        }
    }
    px
}

/// Arquivo .ico com imagens BMP de 32 bits
#[cfg(windows)]
fn ico(tamanhos: &[u32]) -> Vec<u8> {
    let imagens: Vec<Vec<u8>> = tamanhos
        .iter()
        .map(|&n| {
            let rgba = desenho(n);
            let mut b = Vec::new();
            for v in [40u32, n, n * 2] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            b.extend_from_slice(&1u16.to_le_bytes());
            b.extend_from_slice(&32u16.to_le_bytes());
            b.extend_from_slice(&[0u8; 24]);
            for y in (0..n).rev() {
                for x in 0..n {
                    let i = ((y * n + x) * 4) as usize;
                    b.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
                }
            }
            let linha_mascara = n.div_ceil(32) * 4;
            b.extend(std::iter::repeat_n(0u8, (linha_mascara * n) as usize));
            b
        })
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(tamanhos.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * tamanhos.len() as u32;
    for (n, img) in tamanhos.iter().zip(&imagens) {
        let lado = if *n >= 256 { 0 } else { *n as u8 };
        out.extend_from_slice(&[lado, lado, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in imagens {
        out.extend_from_slice(&img);
    }
    out
}
