//! Configuración por categorías. Solo dibuja al recibir entrada o un cambio de estado.
//! La ventana es de vidrio: un tinte translúcido sobre lo de atrás, difuminado por `backdrop`.
//! El bucle despacha los mensajes de la isla; los comandos se ejecutan sin préstamos de App.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicIsize, Ordering};

use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Paint, Pixmap, Point, SpreadMode, Transform,
};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::backdrop::LazyBackdrop;
use crate::color_picker::{Action as PickerAction, Picker};
use crate::island::{self, LabelArea, LayoutAreas, TextArea};
use crate::menu::Item;
use crate::settings::{IslandColor, IslandStyle};
use crate::text::TextRenderer;
use crate::Surface;

pub struct Category {
    pub title: String,
    pub description: String,
    pub items: Vec<Item>,
}

static WINDOW: AtomicIsize = AtomicIsize::new(0);

const WIDTH: f32 = 720.0;
const HEIGHT: f32 = 548.0;
const CONTENT_X: f32 = 208.0;
const CONTENT_Y: f32 = 132.0;
const CONTENT_BOTTOM: f32 = 500.0;

// Colores de la marca, tomados del logo de Nocho: la cinta crema y la cinta pizarra.
/// Crema del logo: acentos, interruptores encendidos y deslizadores.
const CREAM: [u8; 3] = [237, 227, 210];
/// Fondo de la ventana: la pizarra llevada casi a negro.
const BASE: [u8; 3] = [21, 23, 28];
/// Opacidad del fondo sobre el desenfoque, arriba y abajo: el texto se lee aun sobre una
/// ventana blanca.
const GLASS_ALPHA: [u8; 2] = [200, 216];
/// Desenfoque de lo que hay detrás (píxeles lógicos).
const GLASS_BLUR: f32 = 34.0;
/// Esquinas de la ventana.
const CORNER: f32 = 20.0;
// Capas de vidrio: blanco apenas opaco sobre el fondo.
const SIDEBAR: [u8; 4] = [255, 255, 255, 12];
const ROW: [u8; 4] = [255, 255, 255, 17];
const FOCUS: [u8; 4] = [255, 255, 255, 38];
/// Categoría elegida.
const SELECTED: [u8; 4] = [255, 255, 255, 34];
/// Canto de luz de los paneles.
const EDGE_LIGHT: [u8; 4] = [255, 255, 255, 22];
/// Interruptor apagado y riel del deslizador.
const TRACK: [u8; 4] = [255, 255, 255, 46];
/// Perilla sobre el riel apagado; sobre el crema va la pizarra oscura.
const KNOB: [u8; 3] = [246, 241, 232];
const KNOB_ON: [u8; 3] = [33, 36, 44];
/// Lado del logo en la cabecera (píxeles lógicos).
const LOGO: f32 = 34.0;

enum Event {
    Down(f32, f32),
    Move(f32, f32),
    Character(char),
    Up,
    Wheel(f32),
    Key(u32, bool),
    Dpi,
    Close,
}

thread_local! {
    /// Desenfoque detrás de la ventana. Aparte del panel: Windows avisa los movimientos en medio
    /// del arrastre, que corre su propio bucle de mensajes.
    static GLASS: RefCell<LazyBackdrop> = RefCell::new(LazyBackdrop::default());
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
}

/// Lleva el desenfoque justo detrás de la ventana, o lo esconde con ella. Devuelve si se ve.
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

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let x = (lp.0 as u16 as i16) as f32;
    let y = ((lp.0 >> 16) as u16 as i16) as f32;
    let event = match msg {
        WM_LBUTTONDOWN => Some(Event::Down(x, y)),
        WM_MOUSEMOVE => Some(Event::Move(x, y)),
        WM_LBUTTONUP | WM_CAPTURECHANGED => Some(Event::Up),
        WM_MOUSEWHEEL => Some(Event::Wheel(((wp.0 >> 16) as u16 as i16) as f32)),
        WM_KEYDOWN => Some(Event::Key(wp.0 as u32, unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0
        })),
        WM_CHAR => char::from_u32(wp.0 as u32).map(Event::Character),
        WM_DPICHANGED => Some(Event::Dpi),
        WM_CLOSE => Some(Event::Close),
        WM_ERASEBKGND => return LRESULT(1),
        _ => None,
    };
    if matches!(msg, WM_WINDOWPOSCHANGED | WM_SHOWWINDOW) && WINDOW.load(Ordering::SeqCst) != 0 {
        let result = unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
        sync_glass(hwnd);
        return result;
    }
    if let Some(event) = event {
        EVENTS.with_borrow_mut(|events| {
            if matches!(event, Event::Move(..)) && matches!(events.back(), Some(Event::Move(..))) {
                events.pop_back();
            }
            events.push_back(event);
        });
        LRESULT(0)
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
}

#[derive(Clone)]
struct Row {
    item: Item,
    top: f32,
    height: f32,
    /// Los diseños van uno al lado del otro: (borde izquierdo, ancho).
    x: f32,
    w: f32,
}

/// Ancho de una fila completa.
const ROW_W: f32 = WIDTH - CONTENT_X - 24.0;
/// Alto de la silueta de un diseño con su nombre, y separación entre una y otra.
const TILE_H: f32 = 128.0;
const TILE_GAP: f32 = 10.0;

/// Diseño que elige esa fila, si es una de las siluetas.
fn row_style(item: &Item) -> Option<IslandStyle> {
    match item {
        Item::Action { id, .. } => crate::tray::style_of(*id),
        _ => None,
    }
}

fn rows(items: &[Item]) -> Vec<Row> {
    fn append(items: &[Item], out: &mut Vec<Row>, y: &mut f32) {
        for item in items {
            if let Item::Group { label, items } = item {
                if !matches!(items.first(), Some(Item::Label(title)) if title == label) {
                    append(&[Item::Label(label.clone())], out, y);
                }
                if items.iter().all(|item| row_style(item).is_some()) && !items.is_empty() {
                    let count = items.len() as f32;
                    let w = (ROW_W - TILE_GAP * (count - 1.0)) / count;
                    for (i, item) in items.iter().enumerate() {
                        out.push(Row {
                            item: item.clone(),
                            top: *y,
                            height: TILE_H,
                            x: CONTENT_X + i as f32 * (w + TILE_GAP),
                            w,
                        });
                    }
                    *y += TILE_H;
                } else {
                    append(items, out, y);
                }
                continue;
            }
            let height = match item {
                Item::Separator => 12.0,
                Item::Label(_) => 30.0,
                Item::Slider { .. } => 72.0,
                Item::DeviceStatus { .. } => 56.0,
                _ => 44.0,
            };
            out.push(Row {
                item: item.clone(),
                top: *y,
                height,
                x: CONTENT_X,
                w: ROW_W,
            });
            *y += height;
        }
    }
    let mut out = Vec::new();
    append(items, &mut out, &mut 0.0);
    out
}

/// Miniatura de un diseño: una pantalla con la isla abierta como se ve de verdad, del color
/// elegido (Portada, con el degradado de una carátula). `(x, y, w, h)` en píxeles físicos.
fn draw_style_preview(
    pixmap: &mut Pixmap,
    style: IslandStyle,
    color: IslandColor,
    (x, y, w, h): (f32, f32, f32, f32),
    s: f32,
) {
    fn gradient(from: [u8; 4], to: [u8; 4], (x, y, w, h): (f32, f32, f32, f32)) -> Paint<'static> {
        let stop = |[r, g, b, a]: [u8; 4]| Color::from_rgba8(r, g, b, a);
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(x, y),
            Point::from_xy(x + w, y + h),
            vec![
                GradientStop::new(0.0, stop(from)),
                GradientStop::new(1.0, stop(to)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            paint.shader = shader;
        }
        paint
    }
    let solid = |[r, g, b]: [u8; 3], a: u8| {
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        paint.set_color_rgba8(r, g, b, a);
        paint
    };
    // La pantalla, con un fondo de escritorio discreto.
    let screen = (x, y, w, h);
    let paint = gradient([116, 128, 158, 150], [62, 66, 92, 150], screen);
    island::fill_rounded_rect(pixmap, &paint, x, y, w, h, 7.0 * s);

    let [r, g, b] = color.body();
    let body = solid([r, g, b], 255);
    let light = color.light();
    // Carátula de muestra.
    const ART: [[u8; 4]; 2] = [[255, 176, 112, 255], [214, 72, 120, 255]];
    let mut rect = |paint: &Paint, x: f32, y: f32, w: f32, h: f32, r: f32| {
        island::fill_rounded_rect(pixmap, paint, x, y, w * s, h * s, r * s);
    };
    let cx = x + w / 2.0;
    let white = |a| solid([255; 3], a);
    match style {
        IslandStyle::Cover => {
            let (cw, ch) = (34.0, 60.0);
            let (left, top) = (cx - cw / 2.0 * s, y + 4.0 * s);
            let area = (left, top, cw * s, ch * s);
            let tint = gradient([150, 74, 86, 235], [66, 30, 52, 245], area);
            rect(&tint, left, top, cw, ch, 6.0);
            let art = (left + 4.0 * s, top + 4.0 * s, 26.0 * s, 26.0 * s);
            rect(
                &gradient(ART[0], ART[1], art),
                art.0,
                art.1,
                26.0,
                26.0,
                3.5,
            );
            rect(&white(230), art.0, top + 34.0 * s, 17.0, 2.5, 1.25);
            rect(&white(120), art.0, top + 38.5 * s, 11.0, 2.0, 1.0);
            rect(&white(60), art.0, top + 44.5 * s, 26.0, 1.5, 0.75);
            rect(&solid(light, 255), art.0, top + 44.5 * s, 12.0, 1.5, 0.75);
            for (i, size) in [3.0, 5.0, 3.0].into_iter().enumerate() {
                let bx = cx + (i as f32 - 1.0) * 8.0 * s - size / 2.0 * s;
                rect(
                    &white(240),
                    bx,
                    top + (52.5 - size / 2.0) * s,
                    size,
                    size,
                    size / 2.0,
                );
            }
        }
        _ => {
            // (ancho, alto, separación del borde, radio)
            let (cw, ch, gap, radius) = match style {
                IslandStyle::Notch => (74.0, 40.0, 0.0, 9.0),
                IslandStyle::Bubble => (66.0, 42.0, 6.0, 15.0),
                _ => (76.0, 42.0, 6.0, 6.0),
            };
            let (left, top) = (cx - cw / 2.0 * s, y + gap * s);
            if style == IslandStyle::Notch {
                let shape = island::notch_path(left, top, cw * s, ch * s, radius * s, 5.0 * s);
                if let Some(path) = shape {
                    pixmap.fill_path(&path, &body, FillRule::Winding, Transform::identity(), None);
                }
            } else {
                rect(&body, left, top, cw, ch, radius);
            }
            let mut rect = |paint: &Paint, x: f32, y: f32, w: f32, h: f32, r: f32| {
                island::fill_rounded_rect(
                    pixmap,
                    paint,
                    left + x * s,
                    top + y * s,
                    w * s,
                    h * s,
                    r * s,
                );
            };
            // La burbuja no lleva pestañas arriba: las páginas van abajo.
            let bubble = style == IslandStyle::Bubble;
            let (pad, row) = if bubble { (9.0, 7.0) } else { (6.0, 11.0) };
            if !bubble {
                rect(&white(70), pad, 5.0, 14.0, 3.0, 1.5);
                rect(&white(34), pad + 16.0, 5.0, 6.0, 3.0, 1.5);
                rect(&white(34), pad + 24.0, 5.0, 6.0, 3.0, 1.5);
            }
            let art = (left + pad * s, top + row * s, 13.0 * s, 13.0 * s);
            rect(&gradient(ART[0], ART[1], art), pad, row, 13.0, 13.0, 3.0);
            rect(&white(230), pad + 17.0, row + 3.0, 22.0, 2.5, 1.25);
            rect(&white(120), pad + 17.0, row + 8.0, 15.0, 2.0, 1.0);
            let bar = cw - 2.0 * pad;
            rect(&white(60), pad, row + 16.5, bar, 1.5, 0.75);
            rect(&solid(light, 255), pad, row + 16.5, bar * 0.45, 1.5, 0.75);
            for (i, size) in [3.0, 5.0, 3.0].into_iter().enumerate() {
                let bx = cw / 2.0 + (i as f32 - 1.0) * 9.0 - size / 2.0;
                rect(
                    &solid(light, 255),
                    bx,
                    row + 23.5 - size / 2.0,
                    size,
                    size,
                    size / 2.0,
                );
            }
            if bubble {
                rect(&white(80), cw / 2.0 - 10.0, 36.0, 9.0, 2.0, 1.0);
                rect(&white(40), cw / 2.0 + 1.0, 36.0, 4.0, 2.0, 1.0);
                rect(&white(40), cw / 2.0 + 7.0, 36.0, 4.0, 2.0, 1.0);
            }
        }
    }
}

struct Panel {
    hwnd: HWND,
    /// Color de la isla: tiñe un poco la ventana y las siluetas.
    color: IslandColor,
    surface: Surface,
    text: TextRenderer,
    scale: f32,
    categories: Vec<Category>,
    category: usize,
    scroll: f32,
    focus: usize,
    dragging: Option<usize>,
    picker: Option<Picker>,
    /// Logo de Nocho para la cabecera (`None` si el shell no lo entregó).
    logo: Option<tiny_skia::Pixmap>,
}

impl Panel {
    fn set_scale(&mut self, scale: f32) -> Result<()> {
        let width = (WIDTH * scale).ceil() as u32;
        let height = (HEIGHT * scale).ceil() as u32;
        self.surface = Surface::new(width, height)?;
        self.text = TextRenderer::with_label_capacity(scale, 40)?;
        self.scale = scale;
        Ok(())
    }

    fn rows(&self) -> Vec<Row> {
        rows(&self.categories[self.category].items)
    }

    fn max_scroll(&self) -> f32 {
        self.rows().last().map_or(0.0, |r| {
            (r.top + r.height - (CONTENT_BOTTOM - CONTENT_Y)).max(0.0)
        })
    }

    fn selectable(&self) -> Vec<usize> {
        self.rows()
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                matches!(row.item, Item::Action { .. } | Item::Slider { .. }).then_some(i)
            })
            .collect()
    }

    fn select_category(&mut self, index: usize) {
        self.category = index;
        self.scroll = 0.0;
        self.focus = 0;
    }

    fn focused_row(&self) -> Option<usize> {
        self.focus
            .checked_sub(self.categories.len())
            .and_then(|i| self.selectable().get(i).copied())
    }

    fn reveal_focus(&mut self) {
        if let Some(index) = self.focused_row() {
            let row = &self.rows()[index];
            let visible = CONTENT_BOTTOM - CONTENT_Y;
            if row.top < self.scroll {
                self.scroll = row.top;
            }
            if row.top + row.height > self.scroll + visible {
                self.scroll = row.top + row.height - visible;
            }
        }
    }

    fn slider_command(&self, index: usize, x: f32) -> Option<usize> {
        let row = self.rows().get(index)?.clone();
        if let Item::Slider {
            id,
            value,
            min,
            max,
            ..
        } = row.item
        {
            let fraction = ((x - CONTENT_X - 16.0) / (WIDTH - CONTENT_X - 64.0)).clamp(0.0, 1.0);
            let next = (min as f32 + fraction * (max - min) as f32).round() as u32;
            (next != value).then_some(id + next as usize)
        } else {
            None
        }
    }

    fn rescale(&mut self) -> Result<()> {
        unsafe {
            let monitor = windows::Win32::Graphics::Gdi::MonitorFromWindow(
                self.hwnd,
                MONITOR_DEFAULTTONEAREST,
            );
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let scale = (dx as f32 / 96.0)
                .min((info.rcWork.right - info.rcWork.left - 24).max(1) as f32 / WIDTH)
                .min((info.rcWork.bottom - info.rcWork.top - 24).max(1) as f32 / HEIGHT);
            if (scale - self.scale).abs() > 0.001 {
                self.set_scale(scale)?;
            }
        }
        Ok(())
    }

    fn render(&mut self) {
        let s = self.scale;
        let mut labels = Vec::new();
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        self.surface.pixmap.fill(Color::TRANSPARENT);
        let [accent_r, accent_g, accent_b] = CREAM;
        let [toggle_r, toggle_g, toggle_b] = CREAM;
        macro_rules! rect {
            ($x:expr, $y:expr, $w:expr, $h:expr, $r:expr, $color:expr) => {{
                let [r, g, b, a] = $color;
                paint.set_color_rgba8(r, g, b, a);
                island::fill_rounded_rect(
                    &mut self.surface.pixmap,
                    &paint,
                    $x * s,
                    $y * s,
                    $w * s,
                    $h * s,
                    $r * s,
                );
            }};
        }
        macro_rules! label {
            ($text:expr, $x:expr, $y:expr, $w:expr, $strong:expr, $alpha:expr) => {
                labels.push(LabelArea {
                    text: $text.to_string(),
                    x: $x * s,
                    y: $y * s,
                    w: $w * s,
                    h: 20.0 * s,
                    style: if $strong {
                        crate::text::LabelStyle::Strong
                    } else {
                        crate::text::LabelStyle::Body
                    },
                    alpha: $alpha,
                    scroll: false,
                    centered: false,
                });
            };
        }
        macro_rules! edge {
            ($x:expr, $y:expr, $w:expr, $h:expr, $r:expr, $color:expr, $line:expr) => {{
                let [r, g, b, a] = $color;
                paint.set_color_rgba8(r, g, b, a);
                let half = $line / 2.0;
                if let Some(path) = island::rounded_rect_path(
                    $x * s + half,
                    $y * s + half,
                    $w * s - $line,
                    $h * s - $line,
                    $r * s - half,
                ) {
                    island::stroke_path(&mut self.surface.pixmap, &paint, &path, $line);
                }
            }};
        }
        // El vidrio: un tinte con algo del color de la isla, más denso abajo. Sin desenfoque
        // (Windows sin efectos de transparencia) queda opaco.
        let glass = sync_glass(self.hwnd);
        let stop = |i: usize, strength: f32| {
            let [r, g, b]: [u8; 3] = std::array::from_fn(|c| {
                let base = f32::from(BASE[c]);
                (base + (f32::from(self.color.0[c]) - base) * strength) as u8
            });
            Color::from_rgba8(r, g, b, if glass { GLASS_ALPHA[i] } else { 255 })
        };
        let mut tint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(0.0, 0.0),
            Point::from_xy(WIDTH * 0.6 * s, HEIGHT * s),
            vec![
                GradientStop::new(0.0, stop(0, 0.24)),
                GradientStop::new(1.0, stop(1, 0.05)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            tint.shader = shader;
        }
        let (full_w, full_h) = (WIDTH * s, HEIGHT * s);
        island::fill_rounded_rect(
            &mut self.surface.pixmap,
            &tint,
            0.0,
            0.0,
            full_w,
            full_h,
            CORNER * s,
        );
        edge!(
            0.0,
            0.0,
            WIDTH,
            HEIGHT,
            CORNER,
            [255, 255, 255, 58],
            s.max(1.0)
        );
        if let Some(logo) = &self.logo {
            // Directo sobre el fondo, sin tesela: sobre una tesela clara el logo se ve recortado
            // y sobre una oscura se pierde su cinta pizarra.
            let (x, y) = (20.0, 16.0);
            let size = (LOGO + 2.0) * s;
            let zoom = size / logo.width() as f32;
            self.surface.pixmap.draw_pixmap(
                0,
                0,
                logo.as_ref(),
                &tiny_skia::PixmapPaint {
                    quality: tiny_skia::FilterQuality::Bicubic,
                    ..Default::default()
                },
                tiny_skia::Transform::from_row(zoom, 0.0, 0.0, zoom, x * s, y * s),
                None,
            );
        }
        rect!(12.0, 76.0, 172.0, HEIGHT - 88.0, 12.0, SIDEBAR);
        edge!(12.0, 76.0, 172.0, HEIGHT - 88.0, 12.0, EDGE_LIGHT, 1.0);
        rect!(WIDTH - 84.0, 18.0, 28.0, 28.0, 8.0, ROW);
        rect!(WIDTH - 48.0, 18.0, 28.0, 28.0, 8.0, FOCUS);
        rect!(
            WIDTH - 75.0,
            32.0,
            10.0,
            1.5,
            0.75,
            [CREAM[0], CREAM[1], CREAM[2], 255]
        );
        label!("×", WIDTH - 39.0, 22.0, 18.0, true, 1.0);
        for (i, category) in self.categories.iter().enumerate() {
            let y = 88.0 + i as f32 * 42.0;
            if i == self.category {
                rect!(20.0, y, 156.0, 36.0, 9.0, SELECTED);
            }
            if self.focus == i {
                rect!(
                    24.0,
                    y + 9.0,
                    3.0,
                    18.0,
                    1.5,
                    [accent_r, accent_g, accent_b, 255]
                );
            }
            label!(
                &category.title,
                34.0,
                y + 8.0,
                136.0,
                i == self.category,
                1.0
            );
        }
        let category = &self.categories[self.category];
        label!(&category.title, CONTENT_X, 78.0, 440.0, true, 1.0);
        label!(&category.description, CONTENT_X, 102.0, 456.0, false, 0.65);
        let focus_row = self.focused_row();
        for (index, row) in self.rows().iter().enumerate() {
            let y = CONTENT_Y + row.top - self.scroll;
            // Filas enteras: no se dibujan etiquetas ni controles debajo de la cabecera o el pie.
            if y < CONTENT_Y || y + row.height > CONTENT_BOTTOM {
                continue;
            }
            if let (Some(style), Item::Action { checked, .. }) = (row_style(&row.item), &row.item) {
                let (x, w, h) = (row.x, row.w, row.height - 8.0);
                let focused = focus_row == Some(index);
                rect!(x, y, w, h, 12.0, if focused { FOCUS } else { ROW });
                draw_style_preview(
                    &mut self.surface.pixmap,
                    style,
                    self.color,
                    ((x + 8.0) * s, (y + 8.0) * s, (w - 16.0) * s, 76.0 * s),
                    s,
                );
                if *checked {
                    let ring = [accent_r, accent_g, accent_b, 255];
                    edge!(x, y, w, h, 12.0, ring, 2.0 * s);
                } else {
                    edge!(x, y, w, h, 12.0, EDGE_LIGHT, 1.0);
                }
                label!(style.name(), x + 4.0, y + 92.0, w - 8.0, *checked, 1.0);
                if let Some(label) = labels.last_mut() {
                    label.centered = true;
                }
                continue;
            }
            if matches!(
                row.item,
                Item::Action { .. } | Item::Slider { .. } | Item::DeviceStatus { .. }
            ) {
                rect!(
                    CONTENT_X,
                    y,
                    WIDTH - CONTENT_X - 24.0,
                    row.height - 5.0,
                    9.0,
                    if focus_row == Some(index) { FOCUS } else { ROW }
                );
            }
            match &row.item {
                Item::Label(text) => {
                    label!(text, CONTENT_X + 2.0, y + 5.0, 460.0, true, 0.65);
                }
                Item::Action {
                    id,
                    label: text,
                    checked,
                } => {
                    label!(
                        text,
                        CONTENT_X + 14.0,
                        y + 10.0,
                        WIDTH - CONTENT_X - 112.0,
                        false,
                        1.0
                    );
                    if crate::tray::is_toggle(*id) {
                        let x = WIDTH - 78.0;
                        rect!(
                            x,
                            y + 11.0,
                            36.0,
                            18.0,
                            9.0,
                            if *checked {
                                [toggle_r, toggle_g, toggle_b, 255]
                            } else {
                                TRACK
                            }
                        );
                        rect!(
                            x + if *checked { 20.0 } else { 3.0 },
                            y + 14.0,
                            12.0,
                            12.0,
                            6.0,
                            {
                                let [r, g, b] = if *checked { KNOB_ON } else { KNOB };
                                [r, g, b, 255]
                            }
                        );
                    } else if *id == crate::tray::CMD_ISLAND_COLOR {
                        // Una muestra del color elegido.
                        let [r, g, b] = self.color.0;
                        rect!(WIDTH - 66.0, y + 9.5, 20.0, 20.0, 10.0, [r, g, b, 255]);
                        edge!(
                            WIDTH - 66.0,
                            y + 9.5,
                            20.0,
                            20.0,
                            10.0,
                            [255, 255, 255, 120],
                            s
                        );
                    } else {
                        label!(
                            if *checked { "✓" } else { "›" },
                            WIDTH - 62.0,
                            y + 9.0,
                            24.0,
                            true,
                            0.85
                        );
                    }
                }
                Item::Slider {
                    label: text,
                    value,
                    min,
                    max,
                    ..
                } => {
                    label!(text, CONTENT_X + 14.0, y + 8.0, 430.0, false, 1.0);
                    let width = WIDTH - CONTENT_X - 64.0;
                    let fraction = (*value - *min) as f32 / (*max - *min).max(1) as f32;
                    rect!(CONTENT_X + 16.0, y + 46.0, width, 4.0, 2.0, TRACK);
                    rect!(
                        CONTENT_X + 16.0,
                        y + 46.0,
                        (width * fraction).max(4.0),
                        4.0,
                        2.0,
                        [accent_r, accent_g, accent_b, 255]
                    );
                    rect!(
                        CONTENT_X + 10.0 + width * fraction,
                        y + 42.0,
                        12.0,
                        12.0,
                        6.0,
                        [KNOB[0], KNOB[1], KNOB[2], 255]
                    );
                }
                Item::DeviceStatus {
                    name,
                    status,
                    icon,
                    charge,
                    ..
                } => {
                    paint.set_color_rgba8(accent_r, accent_g, accent_b, 255);
                    island::draw_notice_icon(
                        &mut self.surface.pixmap,
                        &paint,
                        *icon,
                        (CONTENT_X + 25.0) * s,
                        (y + 24.0) * s,
                        s * 0.7,
                    );
                    let [r, g, b] = charge.color();
                    paint.set_color_rgba8(r, g, b, 255);
                    island::draw_notice_icon(
                        &mut self.surface.pixmap,
                        &paint,
                        island::NoticeIcon::Battery(*charge),
                        (WIDTH - 56.0) * s,
                        (y + 25.5) * s,
                        s,
                    );
                    label!(name, CONTENT_X + 48.0, y + 5.0, 370.0, false, 1.0);
                    label!(status, CONTENT_X + 48.0, y + 26.0, 370.0, false, 0.65);
                }
                _ => {}
            }
        }
        if self.max_scroll() > 0.0 {
            let range = CONTENT_BOTTOM - CONTENT_Y;
            let thumb = (range * range / (range + self.max_scroll())).max(28.0);
            let y = CONTENT_Y + (range - thumb) * self.scroll / self.max_scroll();
            rect!(
                WIDTH - 14.0,
                y,
                3.0,
                thumb,
                1.5,
                [accent_r, accent_g, accent_b, 210]
            );
        }
        label!(
            "Los cambios se guardan automáticamente",
            CONTENT_X,
            518.0,
            440.0,
            false,
            0.55
        );
        if let Some(picker) = &mut self.picker {
            picker.draw(&mut self.surface.pixmap, &mut labels, s);
        }
        let areas = LayoutAreas {
            labels,
            text: TextArea {
                x: (36.0 + LOGO) * s,
                w: (570.0 - LOGO) * s,
                cy: 38.0 * s,
                alpha: if self.picker.is_some() { 0.35 } else { 1.0 },
            },
            time: None,
            lyrics: None,
            seek: None,
        };
        self.surface.copy_to_dib();
        let (w, h) = (self.surface.width, self.surface.height);
        self.text.draw(
            self.surface.dib(),
            w,
            h,
            (0, 0, w, h),
            &areas,
            "Configuración",
            "Nocho",
            0.0,
        );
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

pub enum Change {
    Refresh,
    Activate(usize),
    Color(IslandColor),
}

/// Ventana independiente: permanece abierta al cambiar opciones y se libera por completo al cerrar.
pub fn show<F>(categories: Vec<Category>, color: IslandColor, mut command: F) -> Result<()>
where
    F: FnMut(Change) -> (Vec<Category>, bool),
{
    unsafe {
        let existing = WINDOW.load(Ordering::SeqCst);
        if existing != 0 {
            let hwnd = HWND(existing as *mut _);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            return Ok(());
        }
        let instance = GetModuleHandleW(None)?;
        let class = w!("NochoSettingsWindow");
        let resource = PCWSTR(std::ptr::without_provenance::<u16>(1));
        let icon = LoadIconW(Some(instance.into()), resource)?;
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
        let scale = (dx as f32 / 96.0)
            .min((info.rcWork.right - info.rcWork.left - 24).max(1) as f32 / WIDTH)
            .min((info.rcWork.bottom - info.rcWork.top - 24).max(1) as f32 / HEIGHT);
        let (width, height) = (
            (WIDTH * scale).ceil() as u32,
            (HEIGHT * scale).ceil() as u32,
        );
        let surface = Surface::new(width, height)?;
        let text = TextRenderer::with_label_capacity(scale, 40)?;
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_APPWINDOW,
            class,
            w!("Nocho · Configuración"),
            WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
            info.rcWork.left + (info.rcWork.right - info.rcWork.left - width as i32) / 2,
            info.rcWork.top + (info.rcWork.bottom - info.rcWork.top - height as i32) / 2,
            width as i32,
            height as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        struct Close(HWND);
        impl Drop for Close {
            fn drop(&mut self) {
                WINDOW.store(0, Ordering::SeqCst);
                GLASS.with_borrow_mut(LazyBackdrop::clear);
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = DestroyWindow(self.0);
                }
            }
        }
        WINDOW.store(hwnd.0 as isize, Ordering::SeqCst);
        let _close = Close(hwnd);
        EVENTS.with_borrow_mut(|events| events.clear());
        let mut panel = Panel {
            hwnd,
            color,
            surface,
            text,
            scale,
            categories,
            category: 0,
            scroll: 0.0,
            focus: 0,
            dragging: None,
            picker: None,
            logo: crate::appicon::own((LOGO * scale * 2.0).ceil() as i32),
        };
        panel.render();
        let _ = ShowWindow(hwnd, SW_SHOW);
        // Ya a la vista, con el desenfoque detrás.
        panel.render();
        let _ = SetForegroundWindow(hwnd);
        let mut msg = MSG::default();
        'messages: loop {
            let result = GetMessageW(&mut msg, None, 0, 0).0;
            if result <= 0 {
                if result == 0 {
                    PostQuitMessage(msg.wParam.0 as i32);
                }
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            crate::ui::promote_timers();
            if matches!(
                msg.message,
                crate::battery::WM_BATTERY
                    | crate::update::WM_UPDATE
                    | crate::update::WM_UPDATE_CHECKED
            ) {
                panel.categories = command(Change::Refresh).0;
                panel.scroll = panel.scroll.min(panel.max_scroll());
                panel.render();
            }
            while let Some(event) = EVENTS.with_borrow_mut(|events| events.pop_front()) {
                if let Some(picker) = &mut panel.picker {
                    let action = match event {
                        Event::Close => break 'messages,
                        Event::Dpi => {
                            panel.rescale()?;
                            panel.render();
                            continue;
                        }
                        Event::Down(x, y) => {
                            let action = picker.press(x / panel.scale, y / panel.scale);
                            if picker.dragging() {
                                SetCapture(hwnd);
                            }
                            action
                        }
                        Event::Move(x, y) if picker.dragging() => {
                            picker.drag_to(x / panel.scale, y / panel.scale);
                            PickerAction::Continue
                        }
                        Event::Move(..) | Event::Wheel(_) => continue,
                        Event::Up => {
                            picker.release();
                            let _ = ReleaseCapture();
                            continue;
                        }
                        Event::Key(key, _) => picker.key(key),
                        Event::Character(character) => {
                            if character == '\u{16}' {
                                if let Some(text) = crate::share_ui::clipboard_text(hwnd) {
                                    picker.paste_hex(&text);
                                }
                            } else {
                                picker.character(character);
                            }
                            PickerAction::Continue
                        }
                    };
                    match action {
                        PickerAction::Continue => {}
                        PickerAction::Cancel => panel.picker = None,
                        PickerAction::Apply(selected) => {
                            panel.color = selected;
                            panel.picker = None;
                            panel.categories = command(Change::Color(selected)).0;
                        }
                    }
                    if panel.picker.is_none() {
                        let _ = ReleaseCapture();
                    }
                    panel.render();
                    continue;
                }
                let old_category = panel.category;
                let mut id = None;
                match event {
                    Event::Close => break 'messages,
                    Event::Down(x, y) => {
                        let (x, y) = (x / panel.scale, y / panel.scale);
                        if y < 58.0 && x >= WIDTH - 88.0 {
                            if x >= WIDTH - 52.0 {
                                break 'messages;
                            } else {
                                let _ = ShowWindow(hwnd, SW_MINIMIZE);
                            }
                            continue;
                        }
                        if y < 66.0 {
                            let _ = ReleaseCapture();
                            SendMessageW(
                                hwnd,
                                WM_NCLBUTTONDOWN,
                                Some(WPARAM(HTCAPTION as usize)),
                                Some(LPARAM(0)),
                            );
                        } else if (20.0..184.0).contains(&x) && y >= 88.0 {
                            let index = ((y - 88.0) / 42.0) as usize;
                            if index < panel.categories.len() {
                                panel.select_category(index);
                                panel.focus = index;
                            }
                        } else if x >= CONTENT_X && (CONTENT_Y..CONTENT_BOTTOM).contains(&y) {
                            for (index, row) in panel.rows().iter().enumerate() {
                                let top = CONTENT_Y + row.top - panel.scroll;
                                if top < CONTENT_Y || top + row.height > CONTENT_BOTTOM {
                                    continue;
                                }
                                if (top..top + row.height).contains(&y)
                                    && (row.x..row.x + row.w).contains(&x)
                                {
                                    if let Some(i) =
                                        panel.selectable().iter().position(|r| *r == index)
                                    {
                                        panel.focus = panel.categories.len() + i;
                                    }
                                    match row.item {
                                        Item::Action { id: action, .. } => id = Some(action),
                                        Item::Slider { .. } => {
                                            panel.dragging = Some(index);
                                            SetCapture(hwnd);
                                            id = panel.slider_command(index, x);
                                        }
                                        _ => {}
                                    }
                                    break;
                                }
                            }
                        }
                    }
                    Event::Move(x, _) => {
                        if let Some(index) = panel.dragging {
                            id = panel.slider_command(index, x / panel.scale);
                            if id.is_none() {
                                continue;
                            }
                        } else {
                            continue;
                        }
                    }
                    Event::Up => {
                        panel.dragging = None;
                        let _ = ReleaseCapture();
                    }
                    Event::Character(_) => continue,
                    Event::Wheel(delta) => {
                        panel.scroll =
                            (panel.scroll - delta / 120.0 * 44.0).clamp(0.0, panel.max_scroll());
                    }
                    Event::Dpi => {
                        panel.rescale()?;
                    }
                    Event::Key(key, shift) => match key {
                        0x1B => break 'messages,
                        0x09 => {
                            let count = panel.categories.len() + panel.selectable().len();
                            panel.focus = if shift {
                                (panel.focus + count - 1) % count
                            } else {
                                (panel.focus + 1) % count
                            };
                            panel.reveal_focus();
                        }
                        0x26 | 0x28 if panel.focus < panel.categories.len() => {
                            let count = panel.categories.len();
                            let index =
                                (panel.focus + if key == 0x26 { count - 1 } else { 1 }) % count;
                            panel.select_category(index);
                            panel.focus = index;
                        }
                        0x25 | 0x27 => {
                            if let Some(index) = panel.focused_row() {
                                if let Item::Slider {
                                    id: action,
                                    value,
                                    min,
                                    max,
                                    ..
                                } = panel.rows()[index].item
                                {
                                    let value = if key == 0x25 {
                                        value.saturating_sub(1).max(min)
                                    } else {
                                        (value + 1).min(max)
                                    };
                                    id = Some(action + value as usize);
                                } else if row_style(&panel.rows()[index].item).is_some() {
                                    // Entre siluetas, a los lados.
                                    let next = if key == 0x25 {
                                        index.wrapping_sub(1)
                                    } else {
                                        index + 1
                                    };
                                    let rows = panel.rows();
                                    if rows.get(next).is_some_and(|r| row_style(&r.item).is_some())
                                    {
                                        panel.focus = if key == 0x25 {
                                            panel.focus - 1
                                        } else {
                                            panel.focus + 1
                                        };
                                    }
                                }
                            }
                        }
                        0x20 | 0x0D => {
                            if panel.focus < panel.categories.len() {
                                let index = panel.focus;
                                panel.select_category(index);
                                panel.focus = index;
                            } else if let Some(index) = panel.focused_row() {
                                if let Item::Action { id: action, .. } = panel.rows()[index].item {
                                    id = Some(action);
                                }
                            }
                        }
                        0x21 | 0x22 => {
                            panel.scroll = (panel.scroll + if key == 0x21 { -264.0 } else { 264.0 })
                                .clamp(0.0, panel.max_scroll())
                        }
                        _ => continue,
                    },
                }
                if old_category != panel.category {
                    panel.categories = command(Change::Refresh).0;
                }
                if id == Some(crate::tray::CMD_ISLAND_COLOR) {
                    panel.picker = Some(Picker::new(panel.color));
                } else if let Some(id) = id {
                    let (categories, close) = command(Change::Activate(id));
                    if close {
                        break 'messages;
                    }
                    panel.categories = categories;
                    panel.scroll = panel.scroll.min(panel.max_scroll());
                    let count = panel.categories.len() + panel.selectable().len();
                    panel.focus = panel.focus.min(count.saturating_sub(1));
                }
                panel.render();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Las siluetas van en una sola fila, una al lado de la otra, sin salirse ni pisarse, y lo
    /// que sigue empieza debajo.
    #[test]
    fn los_disenos_se_eligen_por_su_silueta_en_una_fila() {
        let base = (0..100_000)
            .find(|&id| crate::tray::style_of(id).is_some())
            .unwrap();
        let mut items = vec![Item::Group {
            label: "Diseño".into(),
            items: (0..IslandStyle::ALL.len())
                .map(|i| Item::Action {
                    id: base + i,
                    label: String::new(),
                    checked: i == 0,
                })
                .collect(),
        }];
        items.push(Item::Label("Después".into()));
        let rows = rows(&items);
        let tiles: Vec<_> = rows
            .iter()
            .filter(|r| row_style(&r.item).is_some())
            .collect();
        assert_eq!(tiles.len(), IslandStyle::ALL.len());
        for pair in tiles.windows(2) {
            assert_eq!(pair[0].top, pair[1].top);
            assert!(pair[0].x + pair[0].w < pair[1].x);
        }
        let last = tiles.last().unwrap();
        assert!(last.x + last.w <= CONTENT_X + ROW_W + 0.01);
        assert_eq!(rows.last().unwrap().top, last.top + TILE_H);
        // Cada silueta se distingue de las demás.
        let mut seen = std::collections::HashSet::new();
        for style in IslandStyle::ALL {
            let mut pixmap = Pixmap::new(120, 80).unwrap();
            let area = (4.0, 2.0, 112.0, 76.0);
            draw_style_preview(&mut pixmap, style, IslandColor::default(), area, 1.0);
            assert!(seen.insert(pixmap.data().to_vec()), "{style:?}");
        }
    }

    #[test]
    fn grupos_se_integran_sin_duplicar_titulos_y_conservan_las_acciones() {
        let items = vec![Item::Group {
            label: "Dispositivos y batería".into(),
            items: vec![
                Item::Label("Dispositivos y batería".into()),
                Item::Separator,
                Item::Action {
                    id: 1,
                    label: "Avisos".into(),
                    checked: true,
                },
                Item::Group {
                    label: "Detalles".into(),
                    items: vec![Item::Action {
                        id: 2,
                        label: "Actualizar".into(),
                        checked: false,
                    }],
                },
            ],
        }];
        let rows = rows(&items);
        assert_eq!(
            rows.iter()
                .filter(|row| matches!(&row.item,
            Item::Label(label) if label == "Dispositivos y batería"))
                .count(),
            1
        );
        let ids: Vec<_> = rows
            .iter()
            .filter_map(|row| match row.item {
                Item::Action { id, .. } => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(ids, vec![1, 2]);
        for pair in rows.windows(2) {
            assert_eq!(pair[0].top + pair[0].height, pair[1].top);
        }
    }
}
