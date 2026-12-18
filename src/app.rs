//! Графический интерфейс: список пиров, окно удалённого экрана, ввод.

use std::net::SocketAddr;
use std::time::Duration;

use eframe::egui;
use tokio::runtime::Handle;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

use crate::client::Session;
use crate::discovery::{self, Registry};
use crate::protocol::{InputEvent, KeyCode, Mods, MouseButton};

pub struct AppCtx {
    pub peers: Registry,
    pub my_id: String,
    pub my_name: String,
    pub tcp_port: u16,
    pub desk: crate::link::Shared,
    pub handle: Handle,
    pub initial: Option<String>,
    pub server_on: bool,
}

type ConnectResult = Result<Session, String>;

pub struct App {
    ctx: AppCtx,
    session: Option<Session>,
    pending: Option<String>,
    connect_tx: UnboundedSender<ConnectResult>,
    connect_rx: UnboundedReceiver<ConnectResult>,
    texture: Option<egui::TextureHandle>,
    shown_seq: u64,
    /// Захвачена ли клавиатура (клик по картинке, F12 — отпустить).
    grab: bool,
    manual: String,
    note: Option<String>,
    buttons: (bool, bool, bool),
    last_ptr: Option<(i32, i32)>,
    hash: tokio::sync::watch::Receiver<String>,
    full: bool,
    light: bool,
    disconnect_requested: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, ctx: AppCtx) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        cc.egui_ctx.style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(10., 9.);
            s.spacing.button_padding = egui::vec2(13., 8.);
            s.spacing.interact_size.y = 32.;
        });
        let (connect_tx, connect_rx) = mpsc::unbounded_channel();
        let note = ctx.initial.clone();
        Self {
            ctx,
            session: None,
            pending: None,
            connect_tx,
            connect_rx,
            texture: None,
            shown_seq: 0,
            grab: false,
            manual: String::new(),
            note,
            buttons: (false, false, false),
            last_ptr: None,
            hash: tokio::sync::watch::channel(String::new()).1,
            full: false,
            light: false,
            disconnect_requested: false,
        }
    }

    fn start_connect(&mut self, label: String, addr: SocketAddr) {
        if self.pending.is_some() || self.session.is_some() {
            return;
        }
        self.note = None;
        self.pending = Some(format!("{label} ({addr})"));
        let tx = self.connect_tx.clone();
        let name = self.ctx.my_name.clone();
        let (token, rx) = tokio::sync::watch::channel(String::new());
        self.hash = rx;
        self.ctx.handle.spawn(async move {
            let res = crate::client::connect(addr, name, token)
                .await
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(res);
        });
    }

    fn drop_session(&mut self) {
        self.session = None;
        self.texture = None;
        self.shown_seq = 0;
        self.grab = false;
        self.last_ptr = None;
        self.buttons = (false, false, false);
        self.disconnect_requested = false;
    }

    // ---------------------------------------------------------------- панели

    fn top_bar(&mut self, ctx: &egui::Context) {
        let mint = egui::Color32::from_rgb(62, 195, 171);
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(7.);
            ui.horizontal_wrapped(|ui| {
                ui.heading(egui::RichText::new("LanRD").color(mint).strong());
                ui.separator();
                if let Some(s) = &self.session {
                    ui.strong(&s.peer_name);
                    ui.small(format!(
                        "{} · {}×{} · {:.0} fps",
                        s.addr,
                        s.width,
                        s.height,
                        s.state.lock().unwrap().fps
                    ));
                    ui.label(if !s.control {
                        "Просмотр"
                    } else if self.grab {
                        "Ввод включён · F12 отпустить"
                    } else {
                        "Клик для ввода"
                    });
                    if ui
                        .button(if self.full {
                            "В окно"
                        } else {
                            "На весь экран"
                        })
                        .clicked()
                    {
                        self.full = !self.full;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.full));
                    }
                    if ui.button("Отключиться").clicked() {
                        self.disconnect_requested = true;
                    }
                } else {
                    ui.label("Локальная сеть");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(if self.light {
                                "Тёмная тема"
                            } else {
                                "Светлая тема"
                            })
                            .clicked()
                        {
                            self.light = !self.light;
                            ctx.set_visuals(if self.light {
                                egui::Visuals::light()
                            } else {
                                egui::Visuals::dark()
                            });
                        }
                    });
                }
            });
            ui.add_space(7.);
            let mut d = self.ctx.desk.lock().unwrap();
            if !d.peer.is_empty() {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if d.request.is_some() {
                        ui.strong(format!("Запрос от {}", d.peer));
                        ui.label("Сверьте код на обоих экранах:");
                        ui.heading(&d.code);
                        let mut answer = None;
                        if ui.button("Отклонить").clicked() {
                            answer = Some(None)
                        }
                        if ui.button("Только просмотр").clicked() {
                            answer = Some(Some(false))
                        }
                        if ui.button("Разрешить управление").clicked() {
                            answer = Some(Some(true))
                        }
                        if let Some(a) = answer {
                            let _ = d.request.take().unwrap().send(a);
                        }
                    } else {
                        ui.colored_label(
                            egui::Color32::from_rgb(240, 115, 66),
                            format!("Идёт показ: {} · {}", d.peer, d.status),
                        );
                        if ui.button("Прекратить показ").clicked() {
                            if let Some(stop) = d.stop.take() {
                                let _ = stop.send(());
                            }
                        }
                    }
                });
            }
        });
    }
    fn side_panel(&mut self, ctx: &egui::Context) {
        if self.session.is_some() {
            return;
        }
        egui::SidePanel::left("me").exact_width(285.).show(ctx,|ui|{ui.add_space(21.);ui.heading("Этот компьютер");ui.add_space(12.);ui.strong(&self.ctx.my_name);
 let ip=discovery::local_ipv4().map(|ip|format!("{}:{}",ip,self.ctx.tcp_port)).unwrap_or_default();
 if !ip.is_empty(){ui.monospace(&ip);if ui.button("Копировать адрес").clicked(){ctx.copy_text(ip);}}
 let mut d=self.ctx.desk.lock().unwrap();ui.label(if self.ctx.server_on{d.status.as_str()}else{"Режим клиента"});ui.add_space(15.);ui.separator();ui.add_space(12.);ui.strong("Качество показа");ui.small("Для следующего входящего сеанса");for (i,label) in ["Экономное · 10 fps","Обычное · 20 fps","Чёткое · 25 fps"].iter().enumerate(){ui.radio_value(&mut d.preset,i,*label);}
 ui.add_space(18.);ui.separator();ui.add_space(12.);ui.strong("Доступ по запросу");ui.label("Сверяйте код с собеседником. Без вашего согласия экран не передаётся.");
 #[cfg(target_os="macos")]for (title,id) in [("Запись экрана","ScreenCapture"),("Универсальный доступ","Accessibility")]{if ui.button(title).clicked(){let _=std::process::Command::new("/usr/bin/open").arg(format!("x-apple.systempreferences:com.apple.preference.security?Privacy_{id}")).spawn();}}
 });
    }
    fn central(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx,|ui|{if let Some(mut s)=self.session.take(){if self.disconnect_requested{self.drop_session();self.note=None;}else{self.draw_remote(ui,&mut s);self.session=Some(s);}return}
 ui.add_space(20.);if let Some(p)=&self.pending{ui.spinner();ui.heading("Ожидаем подтверждения");ui.label(p);let code=self.hash.borrow().clone();if !code.is_empty(){ui.label("Сверьте код с владельцем второго компьютера");ui.heading(egui::RichText::new(code).monospace().size(34.));}return}
 ui.heading("Подключиться");ui.add_space(10.);ui.horizontal(|ui|{let e=ui.add(egui::TextEdit::singleline(&mut self.manual).hint_text("IP или IP:порт").desired_width(245.));if ui.button("Запросить доступ").clicked() || e.lost_focus()&&ui.input(|i|i.key_pressed(egui::Key::Enter)){let a=self.manual.trim();match a.parse::<SocketAddr>().or_else(|_|format!("{a}:48620").parse()){Ok(addr)=>self.start_connect("По адресу".into(),addr),Err(_)=>self.note=Some("Пример адреса: 192.168.1.25".into())}}});ui.add_space(22.);
 let peers=discovery::peers_except(&self.ctx.peers,&self.ctx.my_id);ui.heading(format!("Компьютеры рядом · {}",peers.len()));ui.add_space(10.);if peers.is_empty(){ui.label("Запустите LanRD на другом компьютере в той же сети. Если список пуст, введите IP выше.");}
 egui::ScrollArea::vertical().show(ui,|ui|{for p in peers{ui.group(|ui|{ui.set_min_width((ui.available_width()-8.).max(0.));ui.horizontal(|ui|{ui.vertical(|ui|{ui.strong(&p.name);ui.small(format!("{} · {} с назад",p.addr,p.age().as_secs()));});ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{if ui.button("Подключиться").clicked(){self.start_connect(p.name.clone(),p.addr);}});});});}});
 });
    }
    fn draw_remote(&mut self, ui: &mut egui::Ui, sess: &mut Session) {
        // ---- обновляем текстуру, если пришёл новый кадр ----
        let frame = sess.state.lock().unwrap().frame.clone();
        if let Some(f) = &frame {
            if f.seq != self.shown_seq || self.texture.is_none() {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [f.width as usize, f.height as usize],
                    &f.rgba,
                );
                match self.texture.as_mut() {
                    Some(t) => t.set(img, egui::TextureOptions::NEAREST),
                    None => {
                        self.texture = Some(ui.ctx().load_texture(
                            "remote",
                            img,
                            egui::TextureOptions::NEAREST,
                        ))
                    }
                }
                self.shown_seq = f.seq;
            }
        }

        let (img_w, img_h) = match &frame {
            Some(f) => (f.width as f32, f.height as f32),
            None => (sess.width as f32, sess.height as f32),
        };

        let avail = ui.available_rect_before_wrap();
        let scale = (avail.width() / img_w.max(1.0))
            .min(avail.height() / img_h.max(1.0))
            .max(0.05);
        let size = egui::vec2(img_w * scale, img_h * scale);
        let rect = egui::Rect::from_center_size(avail.center(), size);
        let resp = ui.allocate_rect(rect, egui::Sense::click());

        if let Some(tex) = &self.texture {
            ui.painter().image(
                tex.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            ui.painter()
                .rect_filled(rect, 2.0, egui::Color32::from_gray(20));
        }

        if !sess.control || frame.is_none() || !self.ctx.desk.lock().unwrap().peer.is_empty() {
            self.grab = false;
            return;
        }
        // ---- клик по картинке = захват клавиатуры ----
        if resp.clicked() {
            self.grab = true;
        }
        if !ui.ctx().input(|i| i.focused) {
            self.grab = false;
        }

        // ---- мышь ----
        let hovered = resp.hover_pos();
        if let Some(p) = hovered {
            let nx = ((p.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
            let ny = ((p.y - rect.min.y) / rect.height()).clamp(0.0, 1.0);
            let key = ((nx * 1000.0) as i32, (ny * 1000.0) as i32);
            if self.last_ptr != Some(key) {
                sess.send_input(InputEvent::PointerMove { x: nx, y: ny });
                self.last_ptr = Some(key);
            }
        }

        let (p1, p2, p3) = ui.ctx().input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.secondary_down(),
                i.pointer.button_down(egui::PointerButton::Middle),
            )
        });
        for (idx, now) in [(0usize, p1), (1, p2), (2, p3)] {
            let prev = match idx {
                0 => self.buttons.0,
                1 => self.buttons.1,
                _ => self.buttons.2,
            };
            if now != prev {
                // Нажатия шлём, только когда курсор над картинкой;
                // отпускания — всегда, чтобы кнопки не залипали.
                if prev || hovered.is_some() {
                    let button = match idx {
                        0 => MouseButton::Left,
                        1 => MouseButton::Right,
                        _ => MouseButton::Middle,
                    };
                    sess.send_input(InputEvent::Button {
                        button,
                        pressed: now,
                    });
                }
                match idx {
                    0 => self.buttons.0 = now,
                    1 => self.buttons.1 = now,
                    _ => self.buttons.2 = now,
                }
            }
        }

        if hovered.is_some() {
            let delta = ui.ctx().input(|i| i.raw_scroll_delta);
            if delta.y.abs() > 0.5 || delta.x.abs() > 0.5 {
                let dy = (-delta.y / 40.0).round() as i32;
                let dx = (-delta.x / 40.0).round() as i32;
                if dy != 0 || dx != 0 {
                    sess.send_input(InputEvent::Wheel { dx, dy });
                }
            }
        }

        // ---- клавиатура ----
        if self.grab {
            let events = ui.ctx().input(|i| i.events.clone());
            for ev in events {
                match ev {
                    egui::Event::Text(t) => {
                        if !t.is_empty() {
                            sess.send_input(InputEvent::Text(t));
                        }
                    }
                    egui::Event::Key {
                        key,
                        pressed,
                        modifiers,
                        ..
                    } => {
                        if pressed && key == egui::Key::F12 && !modifiers.any() {
                            self.grab = false;
                            break;
                        }
                        // Обычные символы приходят отдельным Event::Text.
                        // Здесь — только комбинации и служебные клавиши.
                        let combo = modifiers.ctrl || modifiers.alt || modifiers.command;
                        let kc = match map_key(key) {
                            Some(kc) => Some(kc),
                            None if combo => key_char(key).map(KeyCode::Char),
                            None => None,
                        };
                        if kc.is_none() {
                            continue;
                        }
                        if let Some(kc) = kc {
                            sess.send_input(InputEvent::Key {
                                key: kc,
                                pressed,
                                mods: Mods {
                                    shift: modifiers.shift,
                                    ctrl: modifiers.ctrl,
                                    alt: modifiers.alt,
                                    meta: modifiers.mac_cmd,
                                },
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(res) = self.connect_rx.try_recv() {
            self.pending = None;
            match res {
                Ok(s) => {
                    self.note = Some(format!("Подключено к {}", s.peer_name));
                    self.texture = None;
                    self.shown_seq = 0;
                    self.grab = false;
                    self.last_ptr = None;
                    self.session = Some(s);
                }
                Err(e) => self.note = Some(e),
            }
        }

        if let Some(e) = self.session.as_ref().and_then(|s| s.take_error()) {
            self.note = Some(e);
            self.drop_session();
        }

        if self.full && self.session.is_none() {
            self.full = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        self.top_bar(ctx);
        if let Some(note) = self.note.clone() {
            egui::TopBottomPanel::bottom("note").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(egui::Color32::LIGHT_BLUE, note);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("✕").clicked() {
                            self.note = None;
                        }
                    });
                });
            });
        }

        self.side_panel(ctx);
        self.central(ctx);
        // Частота перерисовки: во время сессии — плавно, иначе — раз в секунду.
        if self.session.is_some() {
            ctx.request_repaint_after(Duration::from_millis(25));
        } else if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            ctx.request_repaint_after(Duration::from_millis(350));
        }
    }
}

/// Буква/цифра клавиши — для комбинаций с Ctrl/Alt/Cmd.
fn key_char(k: egui::Key) -> Option<char> {
    let name = k.name();
    if name.len() == 1 {
        return name.chars().next();
    }
    if let Some(d) = name.strip_prefix("Num") {
        return d.chars().next().filter(|c| c.is_ascii_digit());
    }
    None
}

fn map_key(k: egui::Key) -> Option<KeyCode> {
    use egui::Key as K;
    Some(match k {
        K::Enter => KeyCode::Enter,
        K::Escape => KeyCode::Escape,
        K::Tab => KeyCode::Tab,
        K::Backspace => KeyCode::Backspace,
        K::Delete => KeyCode::Delete,
        K::Home => KeyCode::Home,
        K::End => KeyCode::End,
        K::PageUp => KeyCode::PageUp,
        K::PageDown => KeyCode::PageDown,
        K::ArrowUp => KeyCode::ArrowUp,
        K::ArrowDown => KeyCode::ArrowDown,
        K::ArrowLeft => KeyCode::ArrowLeft,
        K::ArrowRight => KeyCode::ArrowRight,
        K::F1 => KeyCode::F(1),
        K::F2 => KeyCode::F(2),
        K::F3 => KeyCode::F(3),
        K::F4 => KeyCode::F(4),
        K::F5 => KeyCode::F(5),
        K::F6 => KeyCode::F(6),
        K::F7 => KeyCode::F(7),
        K::F8 => KeyCode::F(8),
        K::F9 => KeyCode::F(9),
        K::F10 => KeyCode::F(10),
        K::F11 => KeyCode::F(11),
        K::F12 => KeyCode::F(12),
        _ => return None,
    })
}
