#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod app;
mod capture;
mod client;
mod discovery;
mod input;
mod link;
mod protocol;
mod server;
use eframe::egui;
fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(3)
        .enable_all()
        .build()?;
    let _guard = rt.enter();
    let peers = discovery::new_registry();
    let desk = link::Shared::default();
    desk.lock().unwrap().preset = 1;
    let port = discovery::DEFAULT_TCP_PORT;
    let name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| {
            if cfg!(target_os = "macos") {
                "Mac".into()
            } else {
                "PC".into()
            }
        });
    let id = format!("{:?}-{}", std::time::SystemTime::now(), std::process::id());
    let mut note = None;
    if let Err(e) = discovery::spawn(
        peers.clone(),
        discovery::Announce {
            id: id.clone(),
            name: name.clone(),
            tcp_port: port,
            version: protocol::PROTO_VERSION,
        },
    ) {
        note = Some(format!("Поиск недоступен: {e}. Используйте IP."));
    }
    let server_on = capture::supported();
    if server_on {
        let d = desk.clone();
        let cfg = server::ServerCfg {
            name: name.clone(),
            port,
            desk: d.clone(),
            fps: 20,
            quality: 75,
            max_width: 1600,
            view_only: true,
            input_scale: 1.,
        };
        rt.spawn(async move {
            if let Err(e) = server::run(cfg).await {
                d.lock().unwrap().status = e.to_string();
            }
        });
    }
    let state = app::AppCtx {
        peers,
        my_id: id,
        my_name: name,
        tcp_port: port,
        desk,
        handle: rt.handle().clone(),
        server_on,
        initial: note,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120., 710.])
            .with_min_inner_size([820., 560.])
            .with_icon(egui::IconData {
                rgba: include_bytes!("../assets/icon.rgba").to_vec(),
                width: 128,
                height: 128,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "LanRD",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, state)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
