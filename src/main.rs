// Do not open a console window next to the browser on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use thistle::browser::{Browser, Key, Pointer};
use thistle::canvas::Rect;
use thistle::loader::{Event, Loader};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle};
use winit::keyboard::{Key as WinitKey, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

/// Something that has finished in the background.
struct Done(u64, Event);

type Surface = softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>;

struct App {
    browser: Browser,
    /// Opened when first used. On Linux it must stay open, because the program
    /// that text was copied from is the one that hands it out.
    clipboard: Option<arboard::Clipboard>,
    modifiers: ModifiersState,
    window: Option<(Rc<Window>, Surface)>,
    title: String,
    /// Whether the next drawing was asked for by this program. If not, the
    /// system has lost what was in the window.
    has_requested: bool,
    /// The parts that were drawn last. `None` if it was everything.
    last_damage: Option<Vec<Rect>>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoop::<Done>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let loader = Arc::new(Loader::default());
    let mut browser = Browser::new(move |id, cancel, task| {
        let proxy = proxy.clone();
        // Sending fails only when the window has been closed.
        loader.start(task, cancel, move |event| _ = proxy.send_event(Done(id, event)));
    });
    if let Some(url) = std::env::args().nth(1) {
        browser.open(&url);
    }
    let mut app = App {
        browser,
        clipboard: None,
        modifiers: ModifiersState::empty(),
        window: None,
        title: String::new(),
        has_requested: false,
        last_damage: None,
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

impl App {
    /// Brings the window up to date after any event.
    fn update(&mut self) {
        let Some((window, _)) = &self.window else { return };
        let title = self.browser.window_title();
        if title != self.title {
            window.set_title(&title);
            self.title = title;
        }
        window.set_cursor(match self.browser.pointer() {
            Pointer::Default => CursorIcon::Default,
            Pointer::Hand => CursorIcon::Pointer,
            Pointer::Text => CursorIcon::Text,
            Pointer::Scroll => CursorIcon::NsResize,
        });
        if self.browser.is_damaged() {
            self.has_requested = true;
            window.request_redraw();
        }
    }

    fn draw(&mut self) -> Result<(), softbuffer::SoftBufferError> {
        let Some((window, surface)) = &mut self.window else { return Ok(()) };
        let size = window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(()); // Minimised.
        };
        self.browser.resize(size.width as usize, size.height as usize, window.scale_factor() as f32);
        surface.resize(width, height)?;
        let mut buffer = surface.buffer_mut()?;
        let has_requested = std::mem::take(&mut self.has_requested);
        let damage = self.browser.take_damage().filter(|d| has_requested && !d.is_empty());
        let last = std::mem::replace(&mut self.last_damage, damage.clone());
        // What this buffer is missing depends on when it was last shown.
        let parts = match (buffer.age(), &damage) {
            (1, Some(damage)) => Some(damage.clone()),
            (2, Some(damage)) => last.map(|last| [&last[..], damage].concat()),
            _ => None,
        };
        match parts {
            Some(parts) => parts.into_iter().for_each(|part| self.browser.draw_part(&mut buffer, part)),
            None => self.browser.draw(&mut buffer),
        }
        window.pre_present_notify();
        let size = |n: f32| NonZeroU32::new(n as u32);
        let to_present = damage.unwrap_or_default().into_iter().filter_map(|Rect { x, y, w, h }| {
            Some(softbuffer::Rect { x: x as u32, y: y as u32, width: size(w)?, height: size(h)? })
        });
        match to_present.collect::<Vec<_>>() {
            damage if damage.is_empty() => buffer.present(),
            damage => buffer.present_with_damage(&damage),
        }
    }

    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().inspect_err(|e| eprintln!("no clipboard: {e}")).ok();
        }
        self.clipboard.as_mut()
    }

    fn paste(&mut self) -> Option<Key> {
        // Fails when there is nothing on the clipboard, or no text.
        self.clipboard()?.get_text().ok().map(Key::Paste)
    }

    fn translate(&mut self, key: &WinitKey, text: Option<&str>) -> Option<Key> {
        let (ctrl, alt) = (self.modifiers.control_key(), self.modifiers.alt_key());
        // Right Alt can arrive as Ctrl+Alt, and is for typing.
        if let WinitKey::Named(NamedKey::Insert) = key {
            return match (ctrl, self.browser.shift) {
                (true, false) => Some(Key::Copy),
                (false, true) => self.paste(),
                _ => None,
            };
        }
        if ctrl && !alt {
            return match key.to_text()? {
                "c" | "C" => Some(Key::Copy),
                "x" | "X" => Some(Key::Cut),
                "v" | "V" => self.paste(),
                "l" | "L" => Some(Key::EditAddress),
                "r" | "R" => Some(Key::Reload),
                "a" | "A" => Some(Key::SelectAll),
                _ => None,
            };
        }
        let WinitKey::Named(named) = key else {
            let text = text?.chars().filter(|c| !c.is_control()).collect::<String>();
            return (!alt || ctrl).then_some(Key::Text(text));
        };
        Some(match named {
            NamedKey::ArrowLeft if alt => Key::Back,
            NamedKey::ArrowRight if alt => Key::Forward,
            NamedKey::ArrowLeft => Key::Left,
            NamedKey::ArrowRight => Key::Right,
            NamedKey::ArrowUp => Key::Up,
            NamedKey::ArrowDown => Key::Down,
            NamedKey::Home => Key::Home,
            NamedKey::End => Key::End,
            NamedKey::PageUp => Key::PageUp,
            NamedKey::PageDown => Key::PageDown,
            NamedKey::Enter => Key::Enter,
            NamedKey::Backspace => Key::Backspace,
            NamedKey::Delete => Key::Delete,
            NamedKey::Escape => Key::Escape,
            NamedKey::Space => Key::Text(" ".into()),
            NamedKey::F5 => Key::Reload,
            NamedKey::F6 => Key::EditAddress,
            NamedKey::BrowserBack => Key::Back,
            NamedKey::BrowserForward => Key::Forward,
            _ => return None,
        })
    }
}

impl ApplicationHandler<Done> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attributes =
            Window::default_attributes().with_title("Thistle").with_inner_size(LogicalSize::new(1000, 700));
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::IconExtWindows;
            // The one that build.rs adds to the program.
            attributes.with_window_icon(winit::window::Icon::from_resource(1, None).ok())
        };
        let window = Rc::new(event_loop.create_window(attributes).expect("could not create a window"));
        let context = softbuffer::Context::new(event_loop.owned_display_handle()).expect("could not open the display");
        let surface = Surface::new(&context, window.clone()).expect("could not draw into the window");
        window.request_redraw();
        self.window = Some((window, surface));
    }

    fn user_event(&mut self, _: &ActiveEventLoop, Done(id, event): Done) {
        self.browser.handle(id, event);
        self.update();
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if let StartCause::ResumeTimeReached { .. } = cause {
            self.browser.tick();
            self.update();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(self.browser.wake_at().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    eprintln!("could not draw: {error}");
                }
                return;
            }
            WindowEvent::Resized(size) => {
                self.browser.set_hidden(size.width == 0 || size.height == 0); // Minimised on Windows.
                self.browser.needs_redraw = true;
            }
            WindowEvent::Occluded(is_hidden) => {
                self.browser.set_hidden(is_hidden);
                self.browser.needs_redraw |= !is_hidden;
            }
            WindowEvent::ScaleFactorChanged { .. } => self.browser.needs_redraw = true,
            WindowEvent::Focused(false) => _ = self.browser.stop_autoscroll(),
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers.state();
                self.browser.shift = self.modifiers.shift_key();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if let Some(key) = self.translate(&event.logical_key, event.text.as_deref()) {
                    self.browser.key(key);
                }
                if let Some(text) = self.browser.copied.take()
                    && let Some(clipboard) = self.clipboard()
                    && let Err(error) = clipboard.set_text(text)
                {
                    eprintln!("could not copy: {error}");
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.browser.mouse_moved(position.x as f32, position.y as f32);
            }
            WindowEvent::MouseWheel { delta, .. } => match delta {
                MouseScrollDelta::LineDelta(_, lines) => self.browser.wheel(-lines),
                MouseScrollDelta::PixelDelta(distance) => self.browser.scroll_by(-distance.y as f32),
            },
            WindowEvent::MouseInput { state, button, .. } => match (state, button) {
                (ElementState::Pressed, MouseButton::Left) => self.browser.mouse_pressed(),
                (ElementState::Released, MouseButton::Left) => self.browser.mouse_released(),
                // Elsewhere, this button is for pasting.
                (ElementState::Pressed, MouseButton::Middle) if cfg!(windows) => self.browser.middle_pressed(),
                (ElementState::Released, MouseButton::Middle) => self.browser.middle_released(),
                (ElementState::Pressed, MouseButton::Back) => self.browser.key(Key::Back),
                (ElementState::Pressed, MouseButton::Forward) => self.browser.key(Key::Forward),
                _ => {}
            },
            _ => return,
        }
        self.update();
    }
}
