use super::*;
use app::{Button, Host, Input, Key, Modifiers, Ui, Viewer};
mod display;
mod system;
use display::Display;
pub use system::{cache_budget, free_memory, icon, roots};
use winit::{
    application::ApplicationHandler,
    event::{MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    keyboard::{KeyCode, PhysicalKey},
    window::{Fullscreen, Window, WindowId},
};
pub fn run(path: PathBuf, full: bool, options: Option<grid::Options>) -> Result<()> {
    let device = std::thread::spawn(display::Context::new);
    let el = EventLoop::<Event>::with_user_event().build()?;
    let proxy = Notifier(el.create_proxy());
    let mut app = App {
        device: Some(device),
        proxy,
        path,
        full,
        options,
        state: None,
    };
    el.run_app(&mut app)?;
    #[cfg(feature = "bench")]
    if let Some(s) = &app.state {
        s.gpu.timing.report(&s.gpu.device, &s.gpu.queue);
    }
    Ok(())
}
struct App {
    device: Option<std::thread::JoinHandle<display::Context>>,
    proxy: Notifier,
    path: PathBuf,
    full: bool,
    options: Option<grid::Options>,
    state: Option<Viewer<Display>>,
}
#[derive(Clone)]
pub struct Notifier(EventLoopProxy<Event>);
impl Notifier {
    pub fn send(&self, event: Event) {
        let _ = self.0.send_event(event);
    }
}

impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let mut attrs = Window::default_attributes()
            .with_decorations(false)
            .with_title("Look");
        if let Some(m) = el.primary_monitor() {
            let size = m.size();
            let mut pos = m.position();
            pos.x += (size.width / 12) as i32;
            pos.y += (size.height / 12) as i32;
            attrs = attrs
                .with_inner_size(winit::dpi::PhysicalSize::new(
                    size.width * 5 / 6,
                    size.height * 5 / 6,
                ))
                .with_position(pos);
        }
        if self.full {
            attrs = attrs.with_fullscreen(Some(Fullscreen::Borderless(None)))
        }
        trace!("window_begin");
        let window = Arc::new(el.create_window(attrs).unwrap());
        trace!("window scale={}", window.scale_factor());
        let sz = window.inner_size();
        self.state = Some(Viewer::new(
            self.path.clone(),
            self.options,
            self.proxy.clone(),
            [sz.width.max(1), sz.height.max(1)],
            || self.device.take().unwrap().join().unwrap().attach(window),
        ));
    }
    fn user_event(&mut self, el: &ActiveEventLoop, event: Event) {
        if let Some(s) = &mut self.state {
            s.event(event);
            if s.finished() {
                el.exit()
            }
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some(s) = &mut self.state {
            let next = s.tick(Instant::now());
            el.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil))
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(s) = &mut self.state else { return };
        let input = match event {
            WindowEvent::CloseRequested => Input::Close,
            WindowEvent::DroppedFile(p) => Input::Drop(p),
            // Creation and DPI transitions queue multiple obsolete sizes.
            WindowEvent::Resized(sz)
                if sz.width > 0 && sz.height > 0 && s.host.window.inner_size() == sz =>
            {
                Input::Resize([sz.width, sz.height])
            }
            WindowEvent::Occluded(false) => Input::Exposed,
            WindowEvent::RedrawRequested => Input::Redraw,
            WindowEvent::ModifiersChanged(m) => {
                let m = m.state();
                Input::Modifiers(Modifiers {
                    alt: m.alt_key(),
                    ctrl: m.control_key(),
                    shift: m.shift_key(),
                })
            }
            WindowEvent::Focused(false) => Input::Blur,
            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                let key = match code {
                    KeyCode::AltLeft | KeyCode::AltRight => Key::Alt,
                    KeyCode::ControlLeft | KeyCode::ControlRight => Key::Control,
                    KeyCode::ShiftLeft | KeyCode::ShiftRight => Key::Shift,
                    KeyCode::ArrowLeft => Key::ArrowLeft,
                    KeyCode::ArrowRight => Key::ArrowRight,
                    KeyCode::ArrowUp => Key::ArrowUp,
                    KeyCode::ArrowDown => Key::ArrowDown,
                    KeyCode::PageUp => Key::PageUp,
                    KeyCode::PageDown => Key::PageDown,
                    KeyCode::Home => Key::Home,
                    KeyCode::End => Key::End,
                    KeyCode::KeyA => Key::KeyA,
                    KeyCode::Escape => Key::Escape,
                    KeyCode::Equal | KeyCode::NumpadAdd => Key::Plus,
                    KeyCode::Minus | KeyCode::NumpadSubtract => Key::Minus,
                    KeyCode::Digit0 | KeyCode::Numpad0 => Key::Digit0,
                    KeyCode::KeyQ => Key::KeyQ,
                    KeyCode::F8 => Key::F8,
                    KeyCode::KeyF => Key::KeyF,
                    KeyCode::KeyR => Key::KeyR,
                    KeyCode::Space => Key::Space,
                    KeyCode::KeyW => Key::KeyW,
                    KeyCode::KeyH => Key::KeyH,
                    KeyCode::Digit1 | KeyCode::Numpad1 => Key::Digit1,
                    KeyCode::Backspace => Key::Backspace,
                    KeyCode::Enter => Key::Enter,
                    KeyCode::NumpadEnter => Key::NumpadEnter,
                    KeyCode::Tab => Key::Tab,
                    _ => return,
                };
                Input::Key {
                    key,
                    down: event.state.is_pressed(),
                    repeat: event.repeat,
                }
            }
            WindowEvent::CursorLeft { .. } => Input::Leave,
            WindowEvent::MouseInput { button, state, .. } => Input::Button(
                match button {
                    MouseButton::Left => Button::Left,
                    MouseButton::Right => Button::Right,
                    _ => Button::Other,
                },
                state.is_pressed(),
            ),
            WindowEvent::CursorMoved { position, .. } => {
                Input::Motion((position.x as f32, position.y as f32))
            }
            WindowEvent::MouseWheel { delta, .. } => match delta {
                MouseScrollDelta::LineDelta(x, y) => Input::Wheel(x, y),
                MouseScrollDelta::PixelDelta(p) => Input::Wheel(p.x as f32 / 60., p.y as f32 / 60.),
            },
            _ => return,
        };
        s.input(input);
        if s.finished() {
            el.exit()
        }
    }
}
