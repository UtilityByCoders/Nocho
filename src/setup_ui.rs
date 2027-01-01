//! Ventana de instalación. El instalador (Inno Setup, `installer/nocho.iss`) extrae este mismo
//! .exe en su carpeta temporal y lo abre con `FLAG`: aquí solo se elige y se muestra el avance.
//!
//! Esta ventana no instala ni ejecuta nada. Deja la elección en un archivo junto al .exe, el
//! instalador hace el trabajo y deja el resultado en otro. Si la ventana no llega a abrirse, el
//! instalador muestra su asistente de siempre.
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tiny_skia::{
    Color, GradientStop, LinearGradient, Paint, Pixmap, Point, RadialGradient, SpreadMode,
    Transform,
};
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT,
    SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::backdrop::LazyBackdrop;
use crate::island::{self, LabelArea, LayoutAreas, TextArea};
use crate::text::{LabelStyle, TextRenderer};
use crate::Surface;

/// `nocho.exe --instalador <es|en> <actualiza> <iniciar con Windows> <escritorio>` (0 o 1).
pub const FLAG: &str = "--instalador";

/// Existe mientras la ventana está abierta; el del motor, mientras el instalador la atiende.
/// Los dos nombres se repiten en `installer/nocho.iss`.
const WINDOW_MUTEX: PCWSTR = w!("Local\\Nocho.Instalador.Ventana");
const ENGINE_MUTEX: PCWSTR = w!("Local\\Nocho.Instalador.Motor");
/// Elección para el instalador: dos cifras (iniciar con Windows, escritorio) o `CANCEL`.
const CHOICE_FILE: &str = "eleccion.txt";
const CANCEL: &str = "cancelar";
/// Resultado del instalador: su código de salida (0 = bien).
const RESULT_FILE: &str = "resultado.txt";

const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 456.0;
const MARGIN: f32 = 28.0;
const INNER: f32 = WIDTH - 2.0 * MARGIN;
const CORNER: f32 = 24.0;
const LOGO: f32 = 84.0;
const LOGO_Y: f32 = 40.0;
const ROW_Y: f32 = 218.0;
const ROW_H: f32 = 48.0;
const ROW_STEP: f32 = 56.0;
const BUTTON_Y: f32 = 350.0;
const BUTTON_H: f32 = 46.0;
const CLOSE_X: f32 = WIDTH - 44.0;
const CLOSE_Y: f32 = 16.0;

// Los mismos tonos de la ventana de Configuración.
const CREAM: [u8; 3] = [237, 227, 210];
const DARK: [u8; 3] = [33, 36, 44];
const GLASS_BLUR: f32 = 34.0;

const TIMER: usize = 1;
/// Cadencia mientras algo se mueve y mientras solo se vigila al instalador.
const FRAME_MS: u32 = 15;
const IDLE_MS: u32 = 400;
/// El avance se ve al menos esto: una instalación instantánea parecería un parpadeo.
const MIN_INSTALLING: Duration = Duration::from_millis(1100);
const FADE: Duration = Duration::from_millis(220);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Screen {
    Options,
    Installing,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Target {
    Row(usize),
    Button,
    Close,
}

/// Agrega un texto: (texto, x, y, ancho, alto, estilo, opacidad, centrado).
type AddLabel<'a> = dyn FnMut(&str, f32, f32, f32, f32, LabelStyle, f32, bool) + 'a;

struct Texts {
    window: &'static str,
    tagline: &'static str,
    rows: [&'static str; 2],
    install: &'static str,
    update: &'static str,
    installing: &'static str,
    updating: &'static str,
    wait: &'static str,
    done: &'static str,
    done_hint: &'static str,
    finish: &'static str,
    failed: &'static str,
    failed_hint: &'static str,
    close: &'static str,
    version: &'static str,
}

const SPANISH: Texts = Texts {
    window: "Instalar Nocho",
    tagline: "Tu música, en el borde de la pantalla",
    rows: ["Iniciar con Windows", "Acceso directo en el escritorio"],
    install: "Instalar",
    update: "Actualizar",
    installing: "Instalando Nocho",
    updating: "Actualizando Nocho",
    wait: "Solo tarda unos segundos",
    done: "Nocho está listo",
    done_hint: "Ya lo tienes en el borde de la pantalla",
    finish: "Listo",
    failed: "No se pudo instalar",
    failed_hint: "Cierra Nocho y vuelve a abrir el instalador",
    close: "Cerrar",
    version: "Versión",
};

const ENGLISH: Texts = Texts {
    window: "Install Nocho",
    tagline: "Your music, at the edge of the screen",
    rows: ["Start with Windows", "Desktop shortcut"],
    install: "Install",
    update: "Update",
    installing: "Installing Nocho",
    updating: "Updating Nocho",
    wait: "This only takes a few seconds",
    done: "Nocho is ready",
    done_hint: "You'll find it at the edge of your screen",
    finish: "Done",
    failed: "Nocho couldn't be installed",
    failed_hint: "Close Nocho and open the installer again",
    close: "Close",
    version: "Version",
};

#[derive(Clone, Copy, PartialEq, Debug)]
struct Options {
    update: bool,
    /// Iniciar con Windows, acceso directo en el escritorio.
    checked: [bool; 2],
}

fn parse(args: &[String]) -> Option<(&'static Texts, Options)> {
    let [language, flags @ ..] = args else {
        return None;
    };
    let texts = match language.as_str() {
        "es" => &SPANISH,
        "en" => &ENGLISH,
        _ => return None,
    };
    let [update, autostart, desktop] = flags else {
        return None;
    };
    let flag = |value: &String| match value.as_str() {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    };
    Some((
        texts,
        Options {
            update: flag(update)?,
            checked: [flag(autostart)?, flag(desktop)?],
        },
    ))
}

fn choice(checked: [bool; 2]) -> String {
    checked
        .map(|on| if on { '1' } else { '0' })
        .iter()
        .collect()
}

/// Con otro nombre y luego renombrado: el instalador nunca lee el archivo a medio escribir.
fn write_choice(dir: &Path, text: &str) -> bool {
    let partial = dir.join("eleccion.tmp");
    std::fs::write(&partial, text).is_ok()
        && std::fs::rename(&partial, dir.join(CHOICE_FILE)).is_ok()
}

/// `None` mientras el instalador no haya terminado de escribirlo.
fn read_result(dir: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(dir.join(RESULT_FILE)).ok()?;
    text.trim().parse::<i32>().ok().map(|code| code == 0)
}

fn target_at(screen: Screen, x: f32, y: f32) -> Option<Target> {
    let inside =
        |l: f32, t: f32, w: f32, h: f32| (l..l + w).contains(&x) && (t..t + h).contains(&y);
    if screen == Screen::Installing {
        return None;
    }
    if inside(CLOSE_X, CLOSE_Y, 28.0, 28.0) {
        return Some(Target::Close);
    }
    if inside(MARGIN, BUTTON_Y, INNER, BUTTON_H) {
        return Some(Target::Button);
    }
    (0..2)
        .filter(|_| screen == Screen::Options)
        .find(|i| inside(MARGIN, ROW_Y + *i as f32 * ROW_STEP, INNER, ROW_H))
        .map(Target::Row)
}

fn engine_running() -> bool {
    unsafe {
        OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, ENGINE_MUTEX).is_ok_and(|handle| {
            let _ = CloseHandle(handle);
            true
        })
    }
}

/// Un lector de pantalla no puede leer una ventana dibujada a mano: se deja el asistente normal.
fn screen_reader() -> bool {
    let mut on = BOOL::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENREADER,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
            && on.as_bool()
    }
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
    /// Aparte del panel: Windows avisa los movimientos en medio del arrastre.
    static GLASS: RefCell<LazyBackdrop> = RefCell::new(LazyBackdrop::default());
}

fn sync_glass(hwnd: HWND) -> bool {
    GLASS.with(|glass| {
        let Ok(mut glass) = glass.try_borrow_mut() else {
            return false;
        };
        let mut rect = RECT::default();
        let shown = unsafe {
            IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && GetWindowRect(hwnd, &mut rect).is_ok()
        };
        if !shown {
            if let Some(backdrop) = glass.as_mut() {
                backdrop.hide();
            }
            return false;
        }
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        let scale = w as f32 / WIDTH;
        glass.get_or_create().is_some_and(|backdrop| {
            let shown = backdrop.show(
                hwnd,
                (rect.left, rect.top, w as u32, h as u32),
                (0.0, 0.0, w as f32, h as f32, CORNER * scale),
                (GLASS_BLUR * scale).round() as u32,
                1.0,
            );
            backdrop.place_behind(hwnd);
            shown
        })
    })
}

struct Panel {
    hwnd: HWND,
    dir: PathBuf,
    texts: &'static Texts,
    options: Options,
    screen: Screen,
    /// Cuándo empezó la pantalla actual: para fundirla y mover la barra.
    since: Instant,
    hover: Option<Target>,
    /// Foco del teclado; se dibuja solo después de usarlo.
    focus: Option<Target>,
    surface: Surface,
    text: TextRenderer,
    scale: f32,
    logo: Option<Pixmap>,
}

impl Panel {
    fn go(&mut self, screen: Screen) {
        self.screen = screen;
        self.since = Instant::now();
        self.hover = None;
        self.focus = None;
        self.render();
        self.schedule();
    }

    fn schedule(&self) {
        let moving = self.screen == Screen::Installing || self.since.elapsed() < FADE;
        unsafe {
            SetTimer(
                Some(self.hwnd),
                TIMER,
                if moving { FRAME_MS } else { IDLE_MS },
                None,
            );
        }
    }

    /// Devuelve `false` si hay que cerrar la ventana.
    fn tick(&mut self) -> bool {
        match self.screen {
            Screen::Installing => {
                if self.since.elapsed() >= MIN_INSTALLING {
                    if let Some(ok) = read_result(&self.dir) {
                        self.go(if ok { Screen::Done } else { Screen::Failed });
                        return true;
                    }
                    if !engine_running() {
                        self.go(Screen::Failed);
                        return true;
                    }
                }
                self.render();
            }
            Screen::Options if !engine_running() => return false,
            _ if self.since.elapsed() < FADE + Duration::from_millis(100) => {
                self.render();
                self.schedule();
            }
            _ => {}
        }
        true
    }

    /// Devuelve `false` si hay que cerrar la ventana.
    fn activate(&mut self, target: Target) -> bool {
        match (target, self.screen) {
            (_, Screen::Installing) => true,
            (Target::Row(i), Screen::Options) => {
                self.options.checked[i] = !self.options.checked[i];
                self.render();
                true
            }
            (Target::Button, Screen::Options) => {
                let sent = write_choice(&self.dir, &choice(self.options.checked));
                self.go(if sent {
                    Screen::Installing
                } else {
                    Screen::Failed
                });
                true
            }
            _ => false,
        }
    }

    fn key(&mut self, key: u16, back: bool) -> bool {
        if self.screen == Screen::Installing {
            return true;
        }
        if key == VK_ESCAPE.0 {
            return false;
        }
        if key == VK_RETURN.0 {
            return self.activate(Target::Button);
        }
        if key == VK_SPACE.0 {
            return self.focus.is_none_or(|target| self.activate(target));
        }
        if key == VK_TAB.0 {
            let all = [
                Target::Row(0),
                Target::Row(1),
                Target::Button,
                Target::Close,
            ];
            let order = if self.screen == Screen::Options {
                &all[..]
            } else {
                &all[2..]
            };
            let current = self.focus.and_then(|f| order.iter().position(|t| *t == f));
            let next = match (current, back) {
                (None, false) => 0,
                (None, true) => order.len() - 1,
                (Some(i), false) => (i + 1) % order.len(),
                (Some(i), true) => (i + order.len() - 1) % order.len(),
            };
            self.focus = Some(order[next]);
            self.render();
        }
        true
    }

    fn render(&mut self) {
        let s = self.scale;
        let fade = (self.since.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0);
        // Sale rápido y frena: la pantalla nueva sube unos píxeles hasta su sitio.
        let appear = 1.0 - (1.0 - fade).powi(3);
        let lift = (1.0 - appear) * 8.0;
        let glass = sync_glass(self.hwnd);
        let mut labels: Vec<LabelArea> = Vec::new();
        let pixmap = &mut self.surface.pixmap;
        pixmap.fill(Color::TRANSPARENT);

        let gradient = |shader| {
            let mut paint = Paint {
                anti_alias: true,
                ..Default::default()
            };
            if let Some(shader) = shader {
                paint.shader = shader;
            }
            paint
        };
        let solid = |[r, g, b]: [u8; 3], a: f32| {
            let mut paint = Paint {
                anti_alias: true,
                ..Default::default()
            };
            paint.set_color_rgba8(r, g, b, a.clamp(0.0, 255.0) as u8);
            paint
        };
        let mut fill = |paint: &Paint, x: f32, y: f32, w: f32, h: f32, r: f32| {
            island::fill_rounded_rect(pixmap, paint, x * s, y * s, w * s, h * s, r * s);
        };

        // El vidrio: pizarra translúcida, más densa abajo para que se lea sobre fondo blanco.
        // Sin desenfoque (Windows sin efectos de transparencia) queda opaca.
        let stop = |at, [r, g, b]: [u8; 3], a: u8| {
            GradientStop::new(at, Color::from_rgba8(r, g, b, if glass { a } else { 255 }))
        };
        let tint = gradient(LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(WIDTH * 0.5 * s, HEIGHT * s),
            vec![stop(0.0, [44, 48, 59], 170), stop(1.0, [19, 21, 27], 200)],
            SpreadMode::Pad,
            Transform::identity(),
        ));
        fill(&tint, 0.0, 0.0, WIDTH, HEIGHT, CORNER);
        // Luz crema detrás del logo.
        let center = Point::from_xy(WIDTH / 2.0 * s, (LOGO_Y + LOGO / 2.0) * s);
        let [r, g, b] = CREAM;
        let glow = gradient(RadialGradient::new(
            center,
            0.0,
            center,
            230.0 * s,
            vec![
                GradientStop::new(0.0, Color::from_rgba8(r, g, b, 54)),
                GradientStop::new(0.45, Color::from_rgba8(r, g, b, 20)),
                GradientStop::new(1.0, Color::from_rgba8(r, g, b, 0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ));
        fill(&glow, 0.0, 0.0, WIDTH, HEIGHT, CORNER);

        let white = [255; 3];
        let active = |target| self.hover == Some(target);
        let mut label = |text: &str, x, y, w, h, style, alpha, centered| {
            labels.push(LabelArea {
                text: text.to_string(),
                x: x * s,
                y: y * s,
                w: w * s,
                h: h * s,
                alpha,
                style,
                scroll: false,
                centered,
            });
        };
        let texts = self.texts;
        let heading = |label: &mut AddLabel, title: &str, hint: &str| {
            let y = 226.0 + lift;
            label(
                title,
                MARGIN,
                y,
                INNER,
                24.0,
                LabelStyle::Heading,
                appear,
                true,
            );
            label(
                hint,
                MARGIN,
                y + 28.0,
                INNER,
                20.0,
                LabelStyle::Body,
                0.85 * appear,
                true,
            );
        };
        label(
            "Nocho",
            MARGIN,
            134.0,
            INNER,
            40.0,
            LabelStyle::Display,
            1.0,
            true,
        );
        label(
            texts.tagline,
            MARGIN,
            176.0,
            INNER,
            20.0,
            LabelStyle::Body,
            0.85,
            true,
        );

        let button = match self.screen {
            Screen::Options => {
                for (i, text) in texts.rows.iter().enumerate() {
                    let y = ROW_Y + i as f32 * ROW_STEP + lift;
                    let strength = if active(Target::Row(i)) { 36.0 } else { 21.0 };
                    fill(
                        &solid(white, strength * appear),
                        MARGIN,
                        y,
                        INNER,
                        ROW_H,
                        14.0,
                    );
                    label(
                        text,
                        MARGIN + 16.0,
                        y + 15.5,
                        INNER - 84.0,
                        20.0,
                        LabelStyle::Body,
                        appear,
                        false,
                    );
                    let on = self.options.checked[i];
                    let x = MARGIN + INNER - 54.0;
                    let track = if on { (CREAM, 255.0) } else { (white, 46.0) };
                    fill(
                        &solid(track.0, track.1 * appear),
                        x,
                        y + 13.0,
                        38.0,
                        22.0,
                        11.0,
                    );
                    let knob = if on { DARK } else { [246, 241, 232] };
                    let knob_x = if on { x + 19.0 } else { x + 3.0 };
                    fill(
                        &solid(knob, 255.0 * appear),
                        knob_x,
                        y + 16.0,
                        16.0,
                        16.0,
                        8.0,
                    );
                }
                Some(if self.options.update {
                    texts.update
                } else {
                    texts.install
                })
            }
            Screen::Installing => {
                let title = if self.options.update {
                    texts.updating
                } else {
                    texts.installing
                };
                heading(&mut label, title, texts.wait);
                // No se sabe cuánto falta: un tramo que va y viene, sin fingir un porcentaje.
                let (w, h) = (220.0, 5.0);
                let (x, y) = ((WIDTH - w) / 2.0, 306.0 + lift);
                fill(&solid(white, 40.0 * appear), x, y, w, h, h / 2.0);
                let phase = self.since.elapsed().as_secs_f32() * std::f32::consts::TAU / 2.2;
                let piece = 76.0;
                let at = (1.0 - phase.cos()) / 2.0 * (w - piece);
                fill(&solid(CREAM, 255.0 * appear), x + at, y, piece, h, h / 2.0);
                None
            }
            Screen::Done => {
                heading(&mut label, texts.done, texts.done_hint);
                Some(texts.finish)
            }
            Screen::Failed => {
                heading(&mut label, texts.failed, texts.failed_hint);
                Some(texts.close)
            }
        };
        if let Some(text) = button {
            let tone = if active(Target::Button) { white } else { CREAM };
            fill(&solid(tone, 255.0), MARGIN, BUTTON_Y, INNER, BUTTON_H, 14.0);
            label(
                text,
                MARGIN,
                BUTTON_Y + 14.5,
                INNER,
                20.0,
                LabelStyle::OnAccent,
                1.0,
                true,
            );
            let strength = if active(Target::Close) { 52.0 } else { 20.0 };
            fill(&solid(white, strength), CLOSE_X, CLOSE_Y, 28.0, 28.0, 9.0);
            label(
                "×",
                CLOSE_X,
                CLOSE_Y + 4.0,
                28.0,
                20.0,
                LabelStyle::Heading,
                0.9,
                true,
            );
        }
        label(
            &format!(
                "{} {}  ·  UtilityByCoders",
                texts.version,
                env!("CARGO_PKG_VERSION")
            ),
            MARGIN,
            414.0,
            INNER,
            18.0,
            LabelStyle::Caption,
            1.0,
            true,
        );

        let mut outline = |color: Paint, x: f32, y: f32, w: f32, h: f32, r: f32, line: f32| {
            let half = line / 2.0;
            if let Some(path) = island::rounded_rect_path(
                x * s + half,
                y * s + half,
                w * s - line,
                h * s - line,
                r * s - half,
            ) {
                island::stroke_path(pixmap, &color, &path, line);
            }
        };
        // Canto de luz del vidrio y, si se usa el teclado, el anillo del foco.
        outline(
            solid(white, 58.0),
            0.0,
            0.0,
            WIDTH,
            HEIGHT,
            CORNER,
            s.max(1.0),
        );
        if let Some(target) = self.focus {
            let (x, y, w, h, r) = match target {
                Target::Row(i) => (MARGIN, ROW_Y + i as f32 * ROW_STEP, INNER, ROW_H, 14.0),
                Target::Button => (MARGIN, BUTTON_Y, INNER, BUTTON_H, 14.0),
                Target::Close => (CLOSE_X, CLOSE_Y, 28.0, 28.0, 9.0),
            };
            let (x, y, w, h) = (x - 3.0, y - 3.0, w + 6.0, h + 6.0);
            outline(solid(white, 220.0), x, y, w, h, r + 3.0, 2.0 * s);
        }
        if let Some(logo) = &self.logo {
            let zoom = LOGO * s / logo.width() as f32;
            let x = (WIDTH - LOGO) / 2.0 * s;
            pixmap.draw_pixmap(
                0,
                0,
                logo.as_ref(),
                &tiny_skia::PixmapPaint {
                    quality: tiny_skia::FilterQuality::Bicubic,
                    ..Default::default()
                },
                Transform::from_row(zoom, 0.0, 0.0, zoom, x, LOGO_Y * s),
                None,
            );
        }

        let areas = LayoutAreas {
            labels,
            text: TextArea {
                x: 0.0,
                w: 1.0,
                cy: 0.0,
                alpha: 0.0,
            },
            time: None,
            lyrics: None,
            seek: None,
        };
        self.surface.copy_to_dib();
        let (w, h) = (self.surface.width, self.surface.height);
        let zone = (0, 0, w, h);
        self.text
            .draw(self.surface.dib(), w, h, zone, &areas, "", "", 0.0);
        unsafe {
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                None,
                Some(&SIZE {
                    cx: w as i32,
                    cy: h as i32,
                }),
                Some(self.surface.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    if matches!(msg, WM_WINDOWPOSCHANGED | WM_SHOWWINDOW) {
        let result = default();
        sync_glass(hwnd);
        return result;
    }
    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    if msg == WM_ERASEBKGND {
        return LRESULT(1);
    }
    let mut drag = false;
    // Sin préstamos del panel al llamar a Windows: arrastrar y cerrar vuelven a entrar aquí.
    let keep = PANEL.with(|cell| {
        let mut cell = cell.try_borrow_mut().ok()?;
        let panel = cell.as_mut()?;
        let point = || {
            let x = f32::from(lp.0 as u16 as i16) / panel.scale;
            let y = f32::from((lp.0 >> 16) as u16 as i16) / panel.scale;
            (x, y)
        };
        match msg {
            WM_TIMER => Some(panel.tick()),
            WM_MOUSEMOVE => {
                let (x, y) = point();
                let hover = target_at(panel.screen, x, y);
                if hover != panel.hover {
                    panel.hover = hover;
                    panel.render();
                }
                Some(true)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = point();
                panel.focus = None;
                match target_at(panel.screen, x, y) {
                    Some(target) => Some(panel.activate(target)),
                    None => {
                        drag = true;
                        Some(true)
                    }
                }
            }
            WM_KEYDOWN => {
                let back = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
                Some(panel.key(wp.0 as u16, back))
            }
            // Mientras instala no se cierra: se perdería el resultado.
            WM_CLOSE => Some(panel.screen == Screen::Installing),
            _ => None,
        }
    });
    match keep {
        None => default(),
        Some(keep) => {
            unsafe {
                if !keep {
                    let _ = DestroyWindow(hwnd);
                } else if drag {
                    let _ = ReleaseCapture();
                    SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTCAPTION as usize)),
                        Some(LPARAM(0)),
                    );
                }
            }
            LRESULT(0)
        }
    }
}

/// Muestra la ventana hasta que se cierra. Sin un instalador esperándola no hace nada.
pub fn run(args: &[String]) -> Result<()> {
    let Some((texts, options)) = parse(args) else {
        return Ok(());
    };
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return Ok(());
    };
    if !engine_running() || screen_reader() {
        return Ok(());
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let class = w!("NochoSetupWindow");
        let icon = LoadIconW(
            Some(instance.into()),
            PCWSTR(std::ptr::without_provenance::<u16>(1)),
        )?;
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: icon,
            hIconSm: icon,
            ..Default::default()
        });
        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let work = info.rcWork;
        let scale = (dx as f32 / 96.0).min((work.bottom - work.top - 24).max(1) as f32 / HEIGHT);
        let (width, height) = (
            (WIDTH * scale).ceil() as u32,
            (HEIGHT * scale).ceil() as u32,
        );
        let surface = Surface::new(width, height)?;
        let text = TextRenderer::with_label_capacity(scale, 12)?;
        let title = windows::core::HSTRING::from(texts.window);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_APPWINDOW,
            class,
            &title,
            WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
            work.left + (work.right - work.left - width as i32) / 2,
            work.top + (work.bottom - work.top - height as i32) / 2,
            width as i32,
            height as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let mut panel = Panel {
            hwnd,
            dir: dir.clone(),
            texts,
            options,
            screen: Screen::Options,
            since: Instant::now(),
            hover: None,
            focus: None,
            surface,
            text,
            scale,
            logo: crate::appicon::own((LOGO * scale * 2.0).ceil() as i32),
        };
        panel.render();
        // Ya con todo listo: desde aquí el instalador espera a esta ventana.
        let _window = CreateMutexW(None, false, WINDOW_MUTEX)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        panel.go(Screen::Options);
        PANEL.with(|cell| *cell.borrow_mut() = Some(panel));
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            crate::ui::promote_timers();
        }
        GLASS.with_borrow_mut(LazyBackdrop::clear);
        PANEL.with(|cell| cell.borrow_mut().take());
        // Cerrada sin elegir. Se escribe antes de soltar el mutex: si no, el instalador creería
        // que la ventana falló y abriría su asistente.
        if !dir.join(CHOICE_FILE).exists() {
            write_choice(&dir, CANCEL);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn los_argumentos_del_instalador_se_validan() {
        let (_, options) = parse(&args(&["es", "1", "0", "1"])).unwrap();
        assert!(options.update);
        assert_eq!(options.checked, [false, true]);
        for bad in [
            &[][..],
            &["es"],
            &["fr", "0", "1", "0"],
            &["es", "0", "1", "x"],
            &["es", "0", "1", "0", "0"],
        ] {
            assert!(parse(&args(bad)).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn eleccion_y_resultado_pasan_por_archivos_completos() {
        let dir = tempfile::tempdir().unwrap();
        assert!(write_choice(dir.path(), &choice([true, false])));
        let text = std::fs::read_to_string(dir.path().join(CHOICE_FILE)).unwrap();
        assert_eq!(text, "10");
        assert_eq!(read_result(dir.path()), None);
        for (text, expected) in [("", None), ("0", Some(true)), ("5", Some(false))] {
            std::fs::write(dir.path().join(RESULT_FILE), text).unwrap();
            assert_eq!(read_result(dir.path()), expected);
        }
    }

    #[test]
    fn mientras_instala_no_hay_nada_que_pulsar() {
        let button = (WIDTH / 2.0, BUTTON_Y + 5.0);
        let row = (MARGIN + 5.0, ROW_Y + ROW_STEP + 5.0);
        let at = |screen, (x, y)| target_at(screen, x, y);
        assert_eq!(at(Screen::Options, button), Some(Target::Button));
        assert_eq!(at(Screen::Options, row), Some(Target::Row(1)));
        assert_eq!(at(Screen::Done, row), None);
        assert_eq!(at(Screen::Installing, button), None);
        assert_eq!(at(Screen::Installing, (CLOSE_X + 2.0, CLOSE_Y + 2.0)), None);
    }

    /// Los nombres que comparten esta ventana y el instalador no pueden separarse.
    #[test]
    fn el_instalador_usa_los_mismos_nombres() {
        let script = include_str!("../installer/nocho.iss");
        for name in [
            FLAG,
            CHOICE_FILE,
            RESULT_FILE,
            CANCEL,
            "Local\\Nocho.Instalador.Ventana",
            "Local\\Nocho.Instalador.Motor",
        ] {
            assert!(script.contains(name), "falta {name} en nocho.iss");
        }
    }
}
