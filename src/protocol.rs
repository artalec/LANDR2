//! Сетевой протокол: сообщения + кадрирование поверх TCP.

use serde::{Deserialize, Serialize};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Версия протокола. Несовпадающие версии друг к другу не подключаются.
pub const PROTO_VERSION: u16 = 2;

/// Жёсткий потолок размера одного сообщения (защита от мусора в сокете).
pub const MAX_MSG: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Msg {
    /// Первое сообщение от подключающегося.
    Hello {
        version: u16,
        name: String,
    },
    /// Ответ сервера: параметры экрана удалённой машины.
    Welcome {
        version: u16,
        name: String,
        width: u32,
        height: u32,
        fps: u8,
        control: bool,
    },
    /// Отказ в подключении (неверный токен, занятость и т.п.).
    Reject {
        reason: String,
    },
    /// Кадр экрана в JPEG.
    Frame {
        seq: u64,
        width: u32,
        height: u32,
        data: Vec<u8>,
    },
    /// Событие ввода от клиента к серверу.
    Input(InputEvent),
    Ping,
    Pong,
    Bye,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Наши «логические» клавиши. Всё, что не покрыто здесь, идёт как текст.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyCode {
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    F(u8),
    /// Символ для комбинаций с модификаторами (Ctrl+C, Alt+1 и т.п.).
    Char(char),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InputEvent {
    /// Координаты, нормализованные к 0.0..1.0 относительно удалённого экрана.
    PointerMove {
        x: f32,
        y: f32,
    },
    Button {
        button: MouseButton,
        pressed: bool,
    },
    /// Прокрутка в «строках» (положительное dy — вниз).
    Wheel {
        dx: i32,
        dy: i32,
    },
    Key {
        key: KeyCode,
        pressed: bool,
        mods: Mods,
    },
    /// Текстовый ввод (раскладка, регистр, символы уже разрешены клиентом).
    Text(String),
}

// ---------- Кадрирование ----------

/// Записать сообщение: 4 байта длины (BE) + postcard-полезная нагрузка.
pub async fn write_msg<W>(w: &mut W, msg: &Msg) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    let bytes = postcard::to_allocvec(msg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    w.write_all(&(bytes.len() as u32).to_be_bytes()).await?;
    w.write_all(&bytes).await?;
    Ok(())
}

pub async fn read_msg<R>(r: &mut R) -> io::Result<Msg>
where
    R: AsyncRead + Unpin,
{
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_MSG {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("bad message length: {len}"),
        ));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    postcard::from_bytes(&buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn roundtrip() {
        let (mut a, mut b) = tokio::io::duplex(4096);
        let msg = Msg::Input(InputEvent::Key {
            key: KeyCode::F(5),
            pressed: true,
            mods: Mods {
                ctrl: true,
                ..Default::default()
            },
        });
        let writer = tokio::spawn(async move {
            write_msg(&mut a, &msg).await.unwrap();
        });
        let got = read_msg(&mut b).await.unwrap();
        writer.await.unwrap();
        match got {
            Msg::Input(InputEvent::Key { key, mods, .. }) => {
                assert_eq!(key, KeyCode::F(5));
                assert!(mods.ctrl);
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn rejects_huge_length() {
        let (mut a, mut b) = tokio::io::duplex(64);
        let writer = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let _ = a.write_all(&u32::MAX.to_be_bytes()).await;
        });
        let res = read_msg(&mut b).await;
        writer.await.unwrap();
        assert!(res.is_err());
    }
}
