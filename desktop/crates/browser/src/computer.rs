use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use image::{ImageFormat, RgbImage};
use serde::{Deserialize, Serialize};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{self, ConnectionExt as _, ImageFormat as XImageFormat};
use x11rb::protocol::xtest::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::error::{BrowserError, Result};
use crate::policy::{Action, ActionPolicy, ConfirmationDecision, ConfirmationHandler};

/// A screen coordinate in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: i16,
    pub y: i16,
}

/// Screen dimensions in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenSize {
    pub width: u16,
    pub height: u16,
}

/// A captured frame encoded as PNG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedScreen {
    pub size: ScreenSize,
    pub png: Vec<u8>,
}

/// Mouse buttons supported by the desktop backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

impl MouseButton {
    fn x11_button(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Middle => 2,
            Self::Right => 3,
        }
    }
}

/// Common keyboard keys addressable by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopKey {
    Return,
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
}

/// Capture the current desktop screen.
#[async_trait]
pub trait ScreenCapture: Send + Sync {
    async fn capture_screen(&self) -> Result<CapturedScreen>;
    async fn screen_size(&self) -> Result<ScreenSize>;
}

/// Inject mouse and keyboard events into the desktop session.
#[async_trait]
pub trait InputInjector: Send + Sync {
    async fn move_mouse(&self, point: Point) -> Result<()>;
    async fn click_mouse(&self, button: MouseButton, point: Option<Point>) -> Result<()>;
    async fn type_text(&self, text: &str) -> Result<()>;
    async fn press_key(&self, key: DesktopKey) -> Result<()>;
}

/// X11 implementation backed by XTEST and `GetImage`.
pub struct X11Backend {
    connection: RustConnection,
    screen_index: usize,
    keycodes: HashMap<u32, u8>,
}

impl X11Backend {
    /// Connect to the X display selected by `DISPLAY`.
    pub fn connect() -> Result<Self> {
        if std::env::var_os("DISPLAY").is_none() {
            let wayland = std::env::var_os("WAYLAND_DISPLAY")
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Err(BrowserError::UnsupportedPlatform(format!(
                "no X11 DISPLAY is available (Wayland session: {wayland}); the desktop backend currently requires X11/XWayland"
            )));
        }
        let (connection, screen_index) = RustConnection::connect(None).map_err(|error| {
            BrowserError::UnsupportedPlatform(format!("cannot connect to X11 display: {error}"))
        })?;
        if connection
            .extension_information(xtest::X11_EXTENSION_NAME)
            .map_err(|error| BrowserError::Desktop(error.to_string()))?
            .is_none()
        {
            return Err(BrowserError::UnsupportedPlatform(
                "the X11 server does not provide the XTEST extension".into(),
            ));
        }
        let keycodes = load_keycodes(&connection)?;
        Ok(Self {
            connection,
            screen_index,
            keycodes,
        })
    }

    fn root(&self) -> xproto::Window {
        self.connection.setup().roots[self.screen_index].root
    }

    fn screen(&self) -> &xproto::Screen {
        &self.connection.setup().roots[self.screen_index]
    }

    fn fake_input(&self, kind: u8, detail: u8) -> Result<()> {
        self.connection
            .xtest_fake_input(kind, detail, 0, self.root(), 0, 0, 0)
            .map_err(|error| BrowserError::Desktop(error.to_string()))?
            .check()
            .map_err(|error| BrowserError::Desktop(error.to_string()))
    }

    fn keycode_for(&self, keysym: u32) -> Result<u8> {
        self.keycodes.get(&keysym).copied().ok_or_else(|| {
            BrowserError::Desktop(format!(
                "key is not mapped in the X11 keyboard layout: {keysym}"
            ))
        })
    }
}

fn load_keycodes(connection: &RustConnection) -> Result<HashMap<u32, u8>> {
    let minimum = connection.setup().min_keycode;
    let count = connection.setup().max_keycode - minimum + 1;
    let mapping = connection
        .get_keyboard_mapping(minimum, count)
        .map_err(|error| BrowserError::Desktop(error.to_string()))?
        .reply()
        .map_err(|error| BrowserError::Desktop(error.to_string()))?;
    let per_keycode = mapping.keysyms_per_keycode as usize;
    let mut keycodes = HashMap::new();
    for (index, keysyms) in mapping.keysyms.chunks(per_keycode.max(1)).enumerate() {
        let keycode = minimum + index as u8;
        for &keysym in keysyms {
            keycodes.entry(keysym).or_insert(keycode);
        }
    }
    Ok(keycodes)
}

#[async_trait]
impl ScreenCapture for X11Backend {
    async fn capture_screen(&self) -> Result<CapturedScreen> {
        let screen = self.screen();
        let width = screen.width_in_pixels;
        let height = screen.height_in_pixels;
        let image = self
            .connection
            .get_image(
                XImageFormat::Z_PIXMAP,
                self.root(),
                0,
                0,
                width,
                height,
                0xffff_ffff,
            )
            .map_err(|error| BrowserError::Desktop(error.to_string()))?
            .reply()
            .map_err(|error| BrowserError::Desktop(error.to_string()))?;
        let bytes_per_pixel = match screen.root_depth {
            24 | 32 => 4,
            16 => 2,
            8 => 1,
            depth => {
                return Err(BrowserError::UnsupportedPlatform(format!(
                    "unsupported X11 root depth: {depth}"
                )));
            }
        };
        let mut rgb = RgbImage::new(u32::from(width), u32::from(height));
        for y in 0..height {
            for x in 0..width {
                let offset = ((y as usize * width as usize) + x as usize) * bytes_per_pixel;
                let pixel = match bytes_per_pixel {
                    4 => {
                        let data = image.data.get(offset..offset + 4).ok_or_else(|| {
                            BrowserError::Desktop("X11 image data is truncated".into())
                        })?;
                        image::Rgb([data[2], data[1], data[0]])
                    }
                    2 => {
                        let data = image.data.get(offset..offset + 2).ok_or_else(|| {
                            BrowserError::Desktop("X11 image data is truncated".into())
                        })?;
                        let value = u16::from_le_bytes([data[0], data[1]]);
                        image::Rgb([
                            (((value >> 11) & 0x1f) * 255 / 31) as u8,
                            (((value >> 5) & 0x3f) * 255 / 63) as u8,
                            ((value & 0x1f) * 255 / 31) as u8,
                        ])
                    }
                    _ => {
                        let data = image.data.get(offset).ok_or_else(|| {
                            BrowserError::Desktop("X11 image data is truncated".into())
                        })?;
                        image::Rgb([*data, *data, *data])
                    }
                };
                rgb.put_pixel(u32::from(x), u32::from(y), pixel);
            }
        }
        let mut png = Vec::new();
        rgb.write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
            .map_err(|error| BrowserError::Desktop(error.to_string()))?;
        Ok(CapturedScreen {
            size: ScreenSize { width, height },
            png,
        })
    }

    async fn screen_size(&self) -> Result<ScreenSize> {
        let screen = self.screen();
        Ok(ScreenSize {
            width: screen.width_in_pixels,
            height: screen.height_in_pixels,
        })
    }
}

#[async_trait]
impl InputInjector for X11Backend {
    async fn move_mouse(&self, point: Point) -> Result<()> {
        self.connection
            .xtest_fake_input(
                xproto::MOTION_NOTIFY_EVENT,
                0,
                0,
                self.root(),
                point.x,
                point.y,
                0,
            )
            .map_err(|error| BrowserError::Desktop(error.to_string()))?
            .check()
            .map_err(|error| BrowserError::Desktop(error.to_string()))
    }

    async fn click_mouse(&self, button: MouseButton, point: Option<Point>) -> Result<()> {
        if let Some(point) = point {
            self.move_mouse(point).await?;
        }
        self.fake_input(xproto::KEY_PRESS_EVENT, button.x11_button())?;
        self.fake_input(xproto::KEY_RELEASE_EVENT, button.x11_button())?;
        Ok(())
    }

    async fn type_text(&self, text: &str) -> Result<()> {
        for character in text.chars() {
            let (keysym, shifted) = character_keysym(character)?;
            let keycode = self.keycode_for(keysym)?;
            if shifted {
                let shift = self.keycode_for(0xffe1_u32)?;
                self.fake_input(xproto::KEY_PRESS_EVENT, shift)?;
                self.fake_input(xproto::KEY_PRESS_EVENT, keycode)?;
                self.fake_input(xproto::KEY_RELEASE_EVENT, keycode)?;
                self.fake_input(xproto::KEY_RELEASE_EVENT, shift)?;
            } else {
                self.fake_input(xproto::KEY_PRESS_EVENT, keycode)?;
                self.fake_input(xproto::KEY_RELEASE_EVENT, keycode)?;
            }
        }
        Ok(())
    }

    async fn press_key(&self, key: DesktopKey) -> Result<()> {
        let keysym = desktop_keysym(key);
        let keycode = self.keycode_for(keysym)?;
        self.fake_input(xproto::KEY_PRESS_EVENT, keycode)?;
        self.fake_input(xproto::KEY_RELEASE_EVENT, keycode)?;
        Ok(())
    }
}

fn character_keysym(character: char) -> Result<(u32, bool)> {
    match character {
        'a'..='z' => Ok((character as u32, false)),
        'A'..='Z' => Ok((character.to_ascii_lowercase() as u32, true)),
        '0'..='9' => Ok((character as u32, false)),
        ' ' => Ok((0x20, false)),
        '-' => Ok((0x2d, false)),
        '_' => Ok((0x2d, true)),
        '=' => Ok((0x3d, false)),
        '+' => Ok((0x3d, true)),
        '[' => Ok((0x5b, false)),
        '{' => Ok((0x5b, true)),
        ']' => Ok((0x5d, false)),
        '}' => Ok((0x5d, true)),
        '\\' => Ok((0x5c, false)),
        '|' => Ok((0x5c, true)),
        ';' => Ok((0x3b, false)),
        ':' => Ok((0x3b, true)),
        '\'' => Ok((0x27, false)),
        '"' => Ok((0x27, true)),
        ',' => Ok((0x2c, false)),
        '<' => Ok((0x2c, true)),
        '.' => Ok((0x2e, false)),
        '>' => Ok((0x2e, true)),
        '/' => Ok((0x2f, false)),
        '?' => Ok((0x2f, true)),
        '`' => Ok((0x60, false)),
        '~' => Ok((0x60, true)),
        '\n' => Ok((0xff0d, false)),
        '\t' => Ok((0xff09, false)),
        other => Err(BrowserError::Desktop(format!(
            "character cannot be typed with the X11 backend: {other:?}"
        ))),
    }
}

fn desktop_keysym(key: DesktopKey) -> u32 {
    match key {
        DesktopKey::Return | DesktopKey::Enter => 0xff0d,
        DesktopKey::Escape => 0xff1b,
        DesktopKey::Tab => 0xff09,
        DesktopKey::Backspace => 0xff08,
        DesktopKey::Delete => 0xffff,
        DesktopKey::Left => 0xff51,
        DesktopKey::Right => 0xff53,
        DesktopKey::Up => 0xff52,
        DesktopKey::Down => 0xff54,
        DesktopKey::Home => 0xff50,
        DesktopKey::End => 0xff57,
        DesktopKey::PageUp => 0xff55,
        DesktopKey::PageDown => 0xff56,
        DesktopKey::F(number) => 0xffbe + u32::from(number.saturating_sub(1)),
    }
}

/// Policy-enforcing desktop automation facade.
pub struct ComputerUse {
    capture: Arc<dyn ScreenCapture>,
    input: Arc<dyn InputInjector>,
    action_policy: ActionPolicy,
    confirmation: Arc<dyn ConfirmationHandler>,
    action_timeout: std::time::Duration,
}

impl ComputerUse {
    pub fn new(
        capture: Arc<dyn ScreenCapture>,
        input: Arc<dyn InputInjector>,
        action_policy: ActionPolicy,
        confirmation: Arc<dyn ConfirmationHandler>,
    ) -> Self {
        Self {
            capture,
            input,
            action_policy,
            confirmation,
            action_timeout: std::time::Duration::from_secs(15),
        }
    }

    /// Build the best available backend for the current desktop session.
    pub fn from_platform(
        action_policy: ActionPolicy,
        confirmation: Arc<dyn ConfirmationHandler>,
    ) -> Result<Self> {
        let backend = Arc::new(X11Backend::connect()?);
        Ok(Self::new(
            backend.clone() as Arc<dyn ScreenCapture>,
            backend as Arc<dyn InputInjector>,
            action_policy,
            confirmation,
        ))
    }

    pub fn with_action_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.action_timeout = timeout;
        self
    }

    async fn authorize(&self, action: Action, description: &str) -> Result<()> {
        self.action_policy.check_allowed(action)?;
        if self.action_policy.requires_confirmation(action) {
            let decision = self.confirmation.confirm(action, description).await?;
            if decision != ConfirmationDecision::Allow {
                return Err(BrowserError::ActionDenied(description.to_owned()));
            }
        }
        Ok(())
    }

    async fn timed<T>(
        &self,
        description: &str,
        future: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::time::timeout(self.action_timeout, future)
            .await
            .map_err(|_| BrowserError::Timeout(description.to_owned()))?
    }

    pub async fn screenshot(&self) -> Result<CapturedScreen> {
        self.authorize(Action::Screenshot, "capture desktop screen")
            .await?;
        self.timed("capturing desktop screen", self.capture.capture_screen())
            .await
    }

    pub async fn screen_size(&self) -> Result<ScreenSize> {
        self.capture.screen_size().await
    }

    pub async fn move_mouse(&self, point: Point) -> Result<()> {
        self.authorize(Action::MoveMouse, "move desktop mouse")
            .await?;
        self.timed("moving desktop mouse", self.input.move_mouse(point))
            .await
    }

    pub async fn click(&self, button: MouseButton, point: Option<Point>) -> Result<()> {
        self.authorize(Action::ClickDesktop, "click desktop mouse")
            .await?;
        self.timed(
            "clicking desktop mouse",
            self.input.click_mouse(button, point),
        )
        .await
    }

    pub async fn type_text(&self, text: &str) -> Result<()> {
        self.authorize(Action::TypeDesktop, "type on the desktop")
            .await?;
        self.timed("typing desktop text", self.input.type_text(text))
            .await
    }

    pub async fn press_key(&self, key: DesktopKey) -> Result<()> {
        self.authorize(Action::KeyPress, "press desktop key")
            .await?;
        self.timed("pressing desktop key", self.input.press_key(key))
            .await
    }
}
