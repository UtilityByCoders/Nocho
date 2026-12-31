//! Geometría y dibujo de la isla flotante. Todo en píxeles lógicos; `scale` convierte según el DPI.
//!
//! La isla es un cuadro flotante con las cuatro esquinas redondeadas, separada del borde superior
//! de la pantalla por `TOP_GAP` (sin tocar el techo).
//! En reposo queda una línea superior; al abrirse muestra directamente el reproductor.
//! Expandida muestra una tarjeta flotante: arriba la cabecera con las pestañas (Música,
//! Compartir, Temporizador; la dibuja `workspace`), y en la música la carátula con el título,
//! la barra de progreso, los controles centrados y debajo la letra sincronizada si está activa.
//!
//! El diseño elegido (`IslandStyle`) cambia la forma, no el contenido: la tarjeta flota con las
//! cuatro esquinas redondeadas; el notch va pegado al borde superior con las esquinas
//! de arriba fundidas en él; la burbuja es una píldora flotante. En reposo, la tarjeta
//! deja la línea del borde y los otros dos, una píldora con la carátula, el avance y las barras.
//! Portada es una tarjeta más angosta teñida con el color de la carátula, que se ve en grande;
//! al activar la letra se transforma: la carátula se encoge y los versos ocupan su lugar. Solo
//! lleva el reproductor, sin pestañas: las demás páginas y los avisos se ven como en la tarjeta.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::settings::IslandStyle;

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LinearGradient, Paint, Path, PathBuilder,
    Pattern, Pixmap, Point, Shader, SpreadMode, Transform,
};

/// (ancho, alto, radio de las esquinas)
/// Línea desde la que empieza la animación de apertura.
const RESTING: (f32, f32, f32) = (88.0, 3.0, 1.5);

/// Diseño elegido. Es uno para toda la app y cambia solo desde Configuración, así que se guarda
/// aquí en vez de pasarlo a cada función de geometría.
#[cfg(not(test))]
static STYLE: AtomicU8 = AtomicU8::new(0);
// Las pruebas corren en paralelo: cada una con su diseño.
#[cfg(test)]
thread_local! {
    static STYLE: AtomicU8 = const { AtomicU8::new(0) };
}

pub fn set_style(style: IslandStyle) {
    #[cfg(not(test))]
    STYLE.store(style as u8, Ordering::Relaxed);
    #[cfg(test)]
    STYLE.with(|s| s.store(style as u8, Ordering::Relaxed));
}

pub fn style() -> IslandStyle {
    #[cfg(not(test))]
    let index = STYLE.load(Ordering::Relaxed);
    #[cfg(test)]
    let index = STYLE.with(|s| s.load(Ordering::Relaxed));
    IslandStyle::ALL
        .get(usize::from(index))
        .copied()
        .unwrap_or_default()
}

/// Nada suena: el notch y la burbuja descansan como la tarjeta, en la línea fina del borde.
/// Lo fija `main` cada vez que cambia la música; así la píldora solo aparece mientras suena
/// algo y, el resto del tiempo, no queda una forma a la vista.
static QUIET: AtomicBool = AtomicBool::new(true);

pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

/// Diseño que manda en reposo: el elegido mientras suena música (las tarjetas teñidas, como la
/// tarjeta); si no, la línea de la tarjeta.
fn rest_style() -> IslandStyle {
    rest_style_of(style(), QUIET.load(Ordering::Relaxed))
}

fn rest_style_of(style: IslandStyle, quiet: bool) -> IslandStyle {
    if quiet {
        IslandStyle::Card
    } else {
        style.resting()
    }
}

/// Píldora de reposo del notch y de la burbuja: (ancho, alto, radio), en píxeles lógicos.
const NOTCH_REST: (f32, f32, f32) = (150.0, 26.0, 12.0);
const BUBBLE_REST: (f32, f32, f32) = (150.0, 28.0, 14.0);
/// Separación de la burbuja en reposo respecto del borde superior.
pub(crate) const BUBBLE_REST_GAP: f32 = 6.0;
/// Radio de las "orejas" del notch: la curva cóncava que lo funde con el borde de la pantalla.
pub(crate) const NOTCH_EAR: (f32, f32) = (8.0, 14.0);

/// Forma de reposo del diseño actual: (ancho, alto, radio).
fn resting() -> (f32, f32, f32) {
    match rest_style() {
        IslandStyle::Notch => NOTCH_REST,
        IslandStyle::Bubble => BUBBLE_REST,
        _ => RESTING,
    }
}

/// Separación del borde superior en reposo y abierta.
fn gaps() -> (f32, f32) {
    let rest = if rest_style() == IslandStyle::Bubble {
        BUBBLE_REST_GAP
    } else {
        0.0
    };
    match style() {
        IslandStyle::Notch => (rest, 0.0),
        _ => (rest, TOP_GAP),
    }
}

/// Radio de las esquinas abierta. El de la burbuja es más grande, pero deja dentro de la curva
/// la esquina de las pestañas.
fn open_radius(shape: Shape) -> f32 {
    if tinted_player(shape) {
        return 28.0;
    }
    match style() {
        IslandStyle::Card | IslandStyle::Cover => EXPANDED_LYRICS.2,
        IslandStyle::Notch => 30.0,
        IslandStyle::Bubble => 34.0,
    }
}

/// Ancho lógico de la isla abierta, igual en todas sus páginas.
pub const ISLAND_W: f32 = 420.0;
/// Margen lógico de los bordes de la isla a su contenido.
pub const EDGE: f32 = 14.0;

/// Expandida compacta (sin letra): la cabecera con las pestañas y, debajo, el reproductor.
pub const EXPANDED_COMPACT: (f32, f32, f32) = (ISLAND_W, BUTTONS_Y + PLAY_RADIUS + 16.0, 26.0);

/// Alto lógico que suma la letra sincronizada, debajo de los controles.
const LYRICS_EXTRA: f32 = 86.0;

/// Expandida con letra sincronizada: el mismo ancho, más alta para los versos.
pub const EXPANDED_LYRICS: (f32, f32, f32) = (ISLAND_W, EXPANDED_COMPACT.1 + LYRICS_EXTRA, 26.0);

#[derive(Clone, Copy, Debug, Default)]
pub struct Shape {
    pub lyrics: f32,
    pub notice: f32,
    pub empty_music: bool,
    pub share: bool,
    pub timer: bool,
}

impl Shape {
    /// Se ve el reproductor con una canción (ni otra página ni la música vacía).
    fn player(self) -> bool {
        !self.empty_music && !self.share && !self.timer
    }
}

/// Se ve el reproductor de la tarjeta teñida. Las otras páginas usan la tarjeta.
fn tinted_player(shape: Shape) -> bool {
    style().tinted() && shape.player()
}

/// Con un aviso del sistema (salida de audio, temporizador, atajo, actualización): una sola
/// fila con el ícono y los textos, sin el espacio del reproductor.
const NOTICE: (f32, f32, f32) = (252.0, 68.0, 22.0);
/// Recuadro del ícono del aviso: (margen, lado, radio).
const NOTICE_ICON: (f32, f32, f32) = (9.0, 38.0, 9.0);

/// Separación lógica entre el borde superior de la pantalla y la isla flotante (sin tocar el techo).
const TOP_GAP: f32 = 8.0;
pub const EXPANDED_CONTENT_START: f32 = 0.45;
/// La tarjeta teñida es alta y angosta: su contenido espera a que haya lugar para él.
const TINTED_CONTENT_START: f32 = 0.8;

/// Opacidad del contenido según el avance `p` de la expansión.
pub fn content_alpha(p: f32, shape: Shape) -> f32 {
    let start = if tinted_player(shape) && shape.notice < 0.5 {
        TINTED_CONTENT_START
    } else {
        EXPANDED_CONTENT_START
    };
    ((p - start) / (1.0 - start)).clamp(0.0, 1.0)
}

/// Medidas del reproductor (píxeles lógicos), debajo de la cabecera.
const COVER_PAD_X: f32 = EDGE;
/// Borde superior lógico de la carátula: donde empieza el contenido, bajo la cabecera.
const COVER_PAD_TOP: f32 = crate::workspace::CONTENT_Y;
/// Lado lógico de la carátula expandida.
const COVER_SIZE: f32 = 64.0;
/// Centro vertical lógico del título y el artista, a la derecha de la carátula.
const TEXT_CY: f32 = COVER_PAD_TOP + 26.0;
/// Centro vertical lógico de la fila de tiempos y barra de progreso, bajo la carátula.
const PROGRESS_Y: f32 = COVER_PAD_TOP + COVER_SIZE + 20.0;
/// Centro vertical lógico de los controles, centrados bajo la barra de progreso.
pub const BUTTONS_Y: f32 = PROGRESS_Y + 38.0;
/// Borde izquierdo lógico de las barras de audio, al final de la fila del título.
const BARS_X: f32 = ISLAND_W - EDGE - 20.0;
/// Ancho lógico reservado a cada tiempo, a los lados de la barra de progreso.
const TIME_W: f32 = 40.0;
/// Radio lógico de las esquinas de la carátula.
const COVER_RADIUS: f32 = 14.0;
/// Borde izquierdo lógico de la columna del título, a la derecha de la carátula.
const TEXT_X: f32 = COVER_PAD_X + COVER_SIZE + 14.0;

/// Barra de progreso: grosor (normal y con mouse encima) y zona de clic.
const PROGRESS_THICK: (f32, f32) = (4.0, 6.0);
/// Media altura lógica de la zona de clic: 24 px en total, aunque la barra mida 4.
const PROGRESS_HIT: f32 = 12.0;
/// Lo mismo para la barra de volumen.
const VOLUME_HIT: f32 = 10.0;

/// Margen para que el rebote del resorte no se recorte en el borde de la ventana.
const OVERSHOOT: f32 = 1.08;

/// Radio lógico de la zona de clic (y del resaltado) de los botones.
const BUTTON_RADIUS: f32 = 20.0;
/// Escala de los íconos del reproductor respecto de su tamaño original.
const ICON_SCALE: f32 = 1.15;
/// Radio lógico del círculo (y de la zona de clic) del botón de reproducir: el único relleno.
const PLAY_RADIUS: f32 = 24.0;
/// Radio lógico de la zona de clic de aleatorio y repetir.
const MODE_RADIUS: f32 = 20.0;
/// Distancia lógica del centro de la isla a anterior y siguiente.
const STEP_GAP: f32 = 58.0;
/// Distancia lógica del centro de la isla a aleatorio y repetir.
const MODE_GAP: f32 = 110.0;

/// Ancho lógico de la burbuja abierta: más angosta que la tarjeta, como la píldora que creció.
pub const BUBBLE_W: f32 = 380.0;

/// Ancho lógico de las páginas de la isla abierta en el diseño actual (el reproductor de la
/// tarjeta teñida es más angosto: ver `open_width`).
pub fn width() -> f32 {
    if style() == IslandStyle::Bubble {
        BUBBLE_W
    } else {
        ISLAND_W
    }
}

/// Ancho lógico de la isla abierta con esta forma, sin contar los avisos.
pub fn open_width(shape: Shape) -> f32 {
    if tinted_player(shape) {
        player(shape).w
    } else {
        width()
    }
}

/// Dónde va cada cosa del reproductor (píxeles lógicos desde la esquina de la isla). La tarjeta
/// y el notch llevan la cabecera con pestañas arriba; la burbuja no tiene cabecera: carátula
/// arriba, controles grandes y las páginas abajo (las dibuja `workspace`).
#[derive(Clone, Copy)]
struct Player {
    w: f32,
    /// Carátula: (x, y, lado, radio).
    cover: (f32, f32, f32, f32),
    /// Título y artista: borde izquierdo, centro vertical y borde derecho.
    text: (f32, f32, f32),
    bars_x: f32,
    /// Barra de progreso: (x, centro vertical, ancho) y grosor (normal, con el mouse encima).
    progress: (f32, f32, f32),
    thick: (f32, f32),
    /// Tiempos: borde izquierdo del actual, del que queda, y borde superior de los dos.
    time: (f32, f32, f32),
    buttons_cy: f32,
    /// Distancia del centro a anterior y siguiente, y a aleatorio y repetir.
    gaps: (f32, f32),
    play_r: f32,
    /// Hay botón de letra a la derecha de los controles.
    lyrics_button: bool,
    /// Alto sin letra.
    compact_h: f32,
    /// Letra: dónde empieza, cuánto alto suma y la mitad del alto que se ve.
    lyrics: (f32, f32, f32),
    /// Una línea fina separa la letra de los controles.
    divider: bool,
    /// Se ven las barras de audio, el ícono de la app y los puntos de las otras apps.
    bars: bool,
    badge: bool,
    dots: bool,
    /// Hay barra de progreso con sus tiempos.
    seek: bool,
    /// Caben los botones de aleatorio y repetir.
    modes: bool,
    /// Dónde va el botón de letra (x, centro vertical), si no es en la fila de los controles.
    lyrics_at: Option<(f32, f32)>,
    /// Opacidad de lo que solo tiene la portada (avance, volumen, aleatorio y repetir) y del
    /// título, que cambia de lugar: menos de 1 mientras la tarjeta se transforma.
    extras: f32,
    text_alpha: f32,
    /// Barra de volumen: (x, centro vertical, ancho).
    volume: Option<(f32, f32, f32)>,
    /// Botón de la salida de audio: [x, y, ancho, alto]. En la tarjeta va en la cabecera.
    output: Option<[f32; 4]>,
}

const CARD_PLAYER: Player = Player {
    w: ISLAND_W,
    cover: (COVER_PAD_X, COVER_PAD_TOP, COVER_SIZE, COVER_RADIUS),
    text: (TEXT_X, TEXT_CY, BARS_X - 12.0),
    bars_x: BARS_X,
    progress: (
        EDGE + TIME_W + 4.0,
        PROGRESS_Y,
        ISLAND_W - 2.0 * (EDGE + TIME_W + 4.0),
    ),
    thick: PROGRESS_THICK,
    time: (EDGE, ISLAND_W - EDGE - TIME_W, PROGRESS_Y - 8.0),
    buttons_cy: BUTTONS_Y,
    gaps: (STEP_GAP, MODE_GAP),
    play_r: PLAY_RADIUS,
    lyrics_button: true,
    compact_h: EXPANDED_COMPACT.1,
    lyrics: (EXPANDED_COMPACT.1, LYRICS_EXTRA, 38.0),
    divider: true,
    bars: true,
    badge: true,
    dots: true,
    seek: true,
    modes: true,
    lyrics_at: None,
    extras: 1.0,
    text_alpha: 1.0,
    volume: None,
    output: None,
};

/// Margen lateral de la burbuja.
const BUBBLE_PAD: f32 = 22.0;
const BUBBLE_BUTTONS_Y: f32 = 150.0;
const BUBBLE_PLAY_R: f32 = 28.0;

const BUBBLE_PLAYER: Player = Player {
    w: BUBBLE_W,
    cover: (BUBBLE_PAD, 20.0, 60.0, 16.0),
    text: (
        BUBBLE_PAD + 60.0 + 14.0,
        50.0,
        BUBBLE_W - BUBBLE_PAD - 20.0 - 12.0,
    ),
    bars_x: BUBBLE_W - BUBBLE_PAD - 20.0,
    progress: (BUBBLE_PAD, 96.0, BUBBLE_W - 2.0 * BUBBLE_PAD),
    thick: (6.0, 8.0),
    time: (BUBBLE_PAD, BUBBLE_W - BUBBLE_PAD - 44.0, 104.0),
    buttons_cy: BUBBLE_BUTTONS_Y,
    gaps: (70.0, 140.0),
    play_r: BUBBLE_PLAY_R,
    lyrics_button: false,
    // Debajo de los controles, las páginas (`workspace::PAGER_SPACE`).
    compact_h: BUBBLE_BUTTONS_Y + BUBBLE_PLAY_R + 8.0 + crate::workspace::PAGER_H + 14.0,
    lyrics: (BUBBLE_BUTTONS_Y + BUBBLE_PLAY_R + 4.0, 32.0, 12.0),
    divider: false,
    ..CARD_PLAYER
};

/// Portada: carátula grande y, debajo, todos los controles con el volumen y la salida de audio.
const COVER_PLAYER: Player = Player {
    w: 240.0,
    cover: (16.0, 16.0, 208.0, 14.0),
    text: (16.0, 253.0, 224.0),
    progress: (16.0, 288.0, 208.0),
    time: (16.0, 240.0 - 16.0 - 44.0, 295.0),
    buttons_cy: 337.0,
    gaps: (49.0, 90.0),
    play_r: 23.0,
    lyrics_at: Some((212.0, 406.0)),
    compact_h: 434.0,
    // Con la letra es más baja: los versos ocupan el lugar de la carátula.
    lyrics: (72.0, -64.0, 0.0),
    divider: false,
    bars: false,
    badge: false,
    volume: Some((38.0, 375.0, 164.0)),
    output: Some([58.0, 392.0, 124.0, 28.0]),
    ..CARD_PLAYER
};

/// Portada con la letra: la canción arriba, los versos y, abajo, los controles principales.
const COVER_LYRICS_PLAYER: Player = Player {
    w: 288.0,
    cover: (16.0, 16.0, 46.0, 10.0),
    text: (74.0, 38.0, 230.0),
    buttons_cy: 336.0,
    gaps: (46.0, 90.0),
    lyrics_at: Some((254.0, 336.0)),
    dots: false,
    seek: false,
    modes: false,
    volume: None,
    output: Some([240.0, 23.0, 32.0, 32.0]),
    ..COVER_PLAYER
};
/// Lo que ocupan los controles debajo de los versos.
const LYRICS_FOOTER: f32 = 62.0;

/// Portada a medio camino (`t`) entre la carátula grande y la letra. La carátula, los controles
/// y el botón de letra se deslizan de un lugar a otro; lo demás se desvanece y aparece en el suyo.
fn cover_player(t: f32) -> Player {
    let t = t.clamp(0.0, 1.0);
    let (from, to) = (COVER_PLAYER, COVER_LYRICS_PLAYER);
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let leaving = (1.0 - t * 4.0).clamp(0.0, 1.0);
    let (ax, ay, aw, ar) = from.cover;
    let (bx, by, bw, br) = to.cover;
    Player {
        w: mix(from.w, to.w),
        cover: (mix(ax, bx), mix(ay, by), mix(aw, bw), mix(ar, br)),
        buttons_cy: mix(from.buttons_cy, to.buttons_cy),
        gaps: (mix(from.gaps.0, to.gaps.0), from.gaps.1),
        lyrics_at: from
            .lyrics_at
            .zip(to.lyrics_at)
            .map(|(a, b)| (mix(a.0, b.0), mix(a.1, b.1))),
        extras: leaving,
        text_alpha: leaving.max(1.0 - (1.0 - t) / 0.2),
        ..if t < 0.5 { from } else { to }
    }
}

fn player(shape: Shape) -> Player {
    match style() {
        IslandStyle::Card | IslandStyle::Notch => CARD_PLAYER,
        IslandStyle::Bubble => BUBBLE_PLAYER,
        IslandStyle::Cover => cover_player(shape.lyrics),
    }
}

/// Botón de la salida de audio de Portada (lo dibuja `workspace`) y su opacidad, según el
/// avance de la letra.
pub fn tinted_output(lyrics: f32) -> ([f32; 4], f32) {
    let player = cover_player(lyrics);
    (player.output.unwrap_or_default(), player.text_alpha)
}

/// La carátula se ve grande: hace falta la imagen de más resolución.
pub fn large_cover(shape: Shape) -> bool {
    tinted_player(shape) && shape.lyrics < 0.95
}

/// Tamaño lógico de la ventana: cabe el cuadro expandido más la separación superior y el rebote.
pub fn window_size() -> (f32, f32) {
    let pager = crate::workspace::PAGER_SPACE;
    let tallest = (crate::workspace::SHARE_HEIGHT + pager)
        .max(crate::workspace::TIMER_HEIGHT + pager)
        .max(EXPANDED_LYRICS.1)
        .max(BUBBLE_PLAYER.compact_h + BUBBLE_PLAYER.lyrics.1)
        .max(COVER_PLAYER.compact_h);
    (
        ISLAND_W * OVERSHOOT + 16.0,
        TOP_GAP + tallest * OVERSHOOT + 16.0,
    )
}

/// Alto de la línea de tiempo que queda pegada al borde superior cuando la isla se oculta sola.
const EDGE_STRIP_H: f32 = 3.0;

/// Ancho en píxeles físicos de la línea (o la píldora) de reposo.
pub fn edge_strip_width(scale: f32) -> f32 {
    resting().0 * scale
}

/// Rectángulo de la píldora de reposo (x, y, ancho, alto, radio), en píxeles físicos.
fn rest_pill(max_w: f32, scale: f32) -> (f32, f32, f32, f32, f32) {
    let (w, h, r) = resting();
    let (w, h, r) = (w * scale, h * scale, r * scale);
    ((max_w - w) / 2.0, gaps().0 * scale, w, h, r)
}

/// Línea de tiempo en el borde superior: indica que la isla sigue disponible.
/// Tocar la línea con el mouse la hace volver; todo su ancho recibe el mouse.
/// `progress`: avance si la app lo informa; `update`: marca una versión nueva con un segmento azul.
/// En el notch y la burbuja es una píldora con la carátula, el avance y las barras
/// (quietas: en reposo no se anima nada, para no gastar).
/// `ghost`: la píldora de la letra la tapa; se dibuja casi transparente, solo para que siga
/// recibiendo el mouse (la letra deja pasar los clics).
#[allow(clippy::too_many_arguments)]
pub fn draw_edge_strip(
    pixmap: &mut Pixmap,
    scale: f32,
    progress: Option<f32>,
    accent: [u8; 3],
    update: bool,
    cover: Option<&Pixmap>,
    playing: bool,
    ghost: bool,
    color: crate::settings::IslandColor,
) {
    if ghost {
        let mut paint = Paint::default();
        paint.set_color_rgba8(0, 0, 0, 1);
        let (x, y, w, h, r) = if rest_style() == IslandStyle::Card {
            let w = edge_strip_width(scale);
            let h = (EDGE_STRIP_H * scale).round().max(2.0);
            ((pixmap.width() as f32 - w) / 2.0, 0.0, w, h, h / 2.0)
        } else {
            rest_pill(pixmap.width() as f32, scale)
        };
        fill_rounded_rect(pixmap, &paint, x, y, w, h, r);
        return;
    }
    if rest_style() != IslandStyle::Card {
        draw_rest_pill(
            pixmap, scale, progress, accent, update, cover, playing, color,
        );
        return;
    }
    let w = edge_strip_width(scale);
    let x = (pixmap.width() as f32 - w) / 2.0;
    let h = (EDGE_STRIP_H * scale).round().max(2.0);
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    // Pista semitransparente: se distingue sobre fondos claros y oscuros.
    paint.set_color_rgba8(0, 0, 0, 170);
    fill_rounded_rect(pixmap, &paint, x, 0.0, w, h, h / 2.0);
    let [r, g, b] = accent;
    match progress {
        Some(fraction) => {
            let filled = w * fraction.clamp(0.0, 1.0);
            if filled >= 1.0 {
                paint.set_color_rgba8(r, g, b, 255);
                fill_rounded_rect(pixmap, &paint, x, 0.0, filled, h, h / 2.0);
            }
        }
        None => {
            // Sin tiempo informado: toda la línea con el color, más tenue.
            paint.set_color_rgba8(r, g, b, 140);
            fill_rounded_rect(pixmap, &paint, x, 0.0, w, h, h / 2.0);
        }
    }
    if update {
        let [r, g, b] = UPDATE_COLOR;
        paint.set_color_rgba8(r, g, b, 255);
        fill_rounded_rect(
            pixmap,
            &paint,
            x + w - 8.0 * scale,
            0.0,
            7.0 * scale,
            h,
            h / 2.0,
        );
    }
}

/// Píldora de reposo del notch y la burbuja: carátula a la izquierda, avance en el medio y
/// barras a la derecha. Sin música, solo la forma con una línea tenue.
#[allow(clippy::too_many_arguments)]
fn draw_rest_pill(
    pixmap: &mut Pixmap,
    scale: f32,
    progress: Option<f32>,
    accent: [u8; 3],
    update: bool,
    cover: Option<&Pixmap>,
    playing: bool,
    color: crate::settings::IslandColor,
) {
    let s = scale;
    let (x, y, w, h, r) = rest_pill(pixmap.width() as f32, s);
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let [r_color, g_color, b_color] = color.body();
    paint.set_color_rgba8(r_color, g_color, b_color, 255);
    let shape = if style() == IslandStyle::Notch {
        notch_path(x, y, w, h, r, NOTCH_EAR.0 * s)
    } else {
        rounded_rect_path(x, y, w, h, r)
    };
    if let Some(path) = shape {
        pixmap.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    if style() == IslandStyle::Bubble {
        paint.set_color_rgba8(255, 255, 255, 30);
        if let Some(border) = rounded_rect_path(x + 0.5, y + 0.5, w - 1.0, h - 1.0, r - 0.5) {
            stroke_path(pixmap, &paint, &border, 1.0);
        }
    }

    let cy = y + h / 2.0;
    let pad = 5.0 * s;
    let side = h - 2.0 * pad;
    let mut left = x + 2.0 * pad;
    if cover.is_some() {
        let radius = if style() == IslandStyle::Bubble {
            side / 2.0
        } else {
            5.0 * s
        };
        draw_cover(pixmap, cover, left, y + pad, side, radius, 1.0);
        left += side + 8.0 * s;
    }
    // Barras quietas a la derecha, con el color de la carátula si suena.
    let bars_w = STATIC_BARS_W * s;
    let bars_x = x + w - 2.0 * pad - bars_w;
    let [ar, ag, ab] = accent;
    if progress.is_some() || cover.is_some() {
        draw_static_bars(pixmap, bars_x, cy, s, accent, playing);
    }
    // Avance entre la carátula y las barras.
    let right = bars_x - 8.0 * s;
    let line_w = (right - left).max(0.0);
    let line_h = 3.0 * s;
    paint.set_color_rgba8(255, 255, 255, 46);
    fill_rounded_rect(
        pixmap,
        &paint,
        left,
        cy - line_h / 2.0,
        line_w,
        line_h,
        line_h / 2.0,
    );
    match progress {
        Some(fraction) => {
            let filled = (line_w * fraction.clamp(0.0, 1.0)).max(line_h);
            paint.set_color_rgba8(ar, ag, ab, 255);
            fill_rounded_rect(
                pixmap,
                &paint,
                left,
                cy - line_h / 2.0,
                filled,
                line_h,
                line_h / 2.0,
            );
        }
        None if cover.is_some() => {
            paint.set_color_rgba8(ar, ag, ab, 140);
            fill_rounded_rect(
                pixmap,
                &paint,
                left,
                cy - line_h / 2.0,
                line_w,
                line_h,
                line_h / 2.0,
            );
        }
        None => {}
    }
    if update {
        let [r, g, b] = UPDATE_COLOR;
        paint.set_color_rgba8(r, g, b, 255);
        fill_circle(
            pixmap,
            &paint,
            x + w - MARK_INSET * s,
            y + MARK_INSET * s,
            MARK_RADIUS * s,
        );
    }
}

/// Marcas de batería baja y de actualización en la píldora: distancia de su centro a la esquina
/// y radio. Caben dentro de la esquina redondeada de la burbuja sin tocar la carátula.
const MARK_INSET: f32 = 7.0;
const MARK_RADIUS: f32 = 2.5;

/// Ancho lógico de las tres barras quietas de la píldora de reposo.
pub(crate) const STATIC_BARS_W: f32 = 3.0 * 2.5 + 2.0 * 2.0;

/// Tres barras quietas (no se animan en reposo), con su borde izquierdo en `x`; en pausa, bajas
/// y tenues.
pub(crate) fn draw_static_bars(
    pixmap: &mut Pixmap,
    x: f32,
    cy: f32,
    s: f32,
    accent: [u8; 3],
    playing: bool,
) {
    let (bar_w, gap) = (2.5 * s, 2.0 * s);
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let [r, g, b] = accent;
    paint.set_color_rgba8(r, g, b, if playing { 255 } else { 110 });
    for (i, level) in [0.5f32, 1.0, 0.7].into_iter().enumerate() {
        let bh = if playing { 11.0 * s * level } else { 3.0 * s };
        let bx = x + i as f32 * (bar_w + gap);
        fill_rounded_rect(pixmap, &paint, bx, cy - bh / 2.0, bar_w, bh, bar_w / 2.0);
    }
}

/// Contorno del notch: arriba recto y pegado al borde, con curvas cóncavas (`ear`) que lo
/// funden con él hacia afuera; abajo, esquinas redondeadas de radio `r`.
pub(crate) fn notch_path(x: f32, y: f32, w: f32, h: f32, r: f32, ear: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w / 2.0).min(h);
    let ear = ear.min(h - r).max(0.0);
    let k = r * KAPPA;
    let (x1, y1) = (x + w, y + h);
    let mut pb = PathBuilder::new();
    pb.move_to(x - ear, y);
    pb.line_to(x1 + ear, y);
    pb.quad_to(x1, y, x1, y + ear);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + ear);
    pb.quad_to(x, y, x - ear, y);
    pb.close();
    pb.finish()
}

/// Botones del reproductor, incluido el interruptor de letra sincronizada.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    Lyrics,
    Shuffle,
    Prev,
    PlayPause,
    Next,
    Repeat,
}

/// Lo que hay bajo el mouse en la isla expandida.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Tab(crate::workspace::Page),
    Share(crate::workspace::ShareAction),
    Button(Button),
    /// Sobre la barra de progreso, en esa fracción (0 a 1) de la canción.
    Seek(f32),
    /// Sobre la carátula, con varias apps sonando: un clic pasa a la siguiente.
    Cover,
    /// Sobre la barra de volumen, en ese nivel (0 a 1).
    Volume(f32),
    /// Sobre el botón de actualización disponible: un clic la instala.
    Update,
    Battery,
    /// Botón de la salida de audio en la cabecera de la música.
    Output,
    /// Atajo de la música sin nada sonando.
    Quick(crate::workspace::Quick),
    /// Botón de la página del temporizador.
    Timer(crate::workspace::TimerAction),
}

const UPDATE_COLOR: [u8; 3] = [75, 166, 255];
const BATTERY_COLOR: [u8; 3] = [255, 174, 66];
const BATTERY_NORMAL_COLOR: [u8; 3] = [210, 218, 232];
const BATTERY_CHARGING_COLOR: [u8; 3] = [104, 214, 128];
const INDICATOR_HIT_R: f32 = 10.0;

#[derive(Clone, Copy, Default)]
pub struct Indicators {
    pub battery: bool,
    pub battery_low: bool,
    /// Carga del dispositivo que menos tiene.
    pub charge: Charge,
    pub update: bool,
    pub hovered: Option<Hit>,
}

/// Distancia lógica entre los centros de la batería y la actualización cuando se ven las dos.
const INDICATOR_GAP: f32 = 26.0;

/// Cuántos indicadores se ven: ocupan lugar en la fila del título.
fn indicator_count(indicators: Indicators) -> f32 {
    f32::from(u8::from(indicators.battery) + u8::from(indicators.update))
}

/// Centro de un indicador: en la cabecera, contra el borde derecho y en la fila de las
/// pestañas, en todas las páginas. Mientras se abre, se desplazan desde la esquina superior
/// derecha.
fn indicator_center(g: &Geometry, p: f32, battery: bool, update: bool, shape: Shape) -> (f32, f32) {
    let p = p.clamp(0.0, 1.0);
    let s = g.scale;
    if tinted_player(shape) {
        // Sin cabecera: abajo a la izquierda, frente al botón de letra. Mientras la tarjeta es
        // chica, dentro de ella.
        let y = g.player.lyrics_at.map_or(0.0, |(_, y)| y);
        let x = match (battery, update) {
            (true, true) => 47.0,
            (true, false) => 30.0,
            _ => 24.0,
        };
        let (left, right) = (g.x0 + 14.0 * s, g.x1() - 14.0 * s);
        return (
            (g.x0 + x * s).min(right).max(left.min(right)),
            g.y0 + (y * s).min((g.h - 14.0 * s).max(g.h / 2.0)),
        );
    }
    if style() == IslandStyle::Bubble {
        // Sin cabecera: en la fila de las páginas, contra el borde derecho.
        let right = g.x1() - 26.0 * s;
        let x = if battery && update {
            right - INDICATOR_GAP * s
        } else {
            right
        };
        let pager_cy = crate::workspace::PAGER_H / 2.0 + 14.0;
        return (x, (g.y0 + g.h - pager_cy * s).max(g.y0 + g.h / 2.0));
    }
    let open_y = crate::workspace::header_center_y();
    // Mientras la isla es angosta queda pegado al borde derecho; al ensancharse llega a su lugar.
    let right = (g.x0 + (ISLAND_W - EDGE - 12.0) * s).min(g.x1() - 14.0 * s);
    let x = if battery && update {
        right - INDICATOR_GAP * s
    } else {
        right
    };
    (x, g.y0 + ((17.0 + (open_y - 17.0) * p) * s).min(g.h / 2.0))
}

/// Ancho lógico que ocupan los indicadores en la cabecera, contando su separación de lo que
/// tienen a la izquierda (0 si no se ve ninguno).
pub fn indicators_width(indicators: Indicators) -> f32 {
    match indicator_count(indicators) as u8 {
        0 => 0.0,
        n => f32::from(n) * INDICATOR_GAP + 4.0,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn indicator_hit_test(
    max_w: f32,
    max_h: f32,
    scale: f32,
    p: f32,
    presence: f32,
    shape: Shape,
    indicators: Indicators,
    x: f32,
    y: f32,
) -> Option<Hit> {
    let g = geometry(max_w, max_h, scale, p, presence, shape);
    if presence < 0.9 || g.alpha < 1.0 {
        return None;
    }
    for (shown, hit, battery) in [
        (indicators.battery, Hit::Battery, true),
        (indicators.update, Hit::Update, false),
    ] {
        if !shown {
            continue;
        }
        let (cx, cy) = indicator_center(&g, p, battery, indicators.update, shape);
        if (x - cx).abs() <= INDICATOR_HIT_R * scale && (y - cy).abs() <= INDICATOR_HIT_R * scale {
            return Some(hit);
        }
    }
    None
}

/// Batería y actualización, en la cabecera de todas las páginas.
fn draw_indicators(
    pixmap: &mut Pixmap,
    g: &Geometry,
    p: f32,
    indicators: Indicators,
    shape: Shape,
) {
    if g.alpha <= 0.0 {
        return;
    }
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let battery_color = if indicators.battery_low {
        BATTERY_COLOR
    } else {
        indicators.charge.color()
    };
    for (shown, hit, battery, icon, color) in [
        (
            indicators.battery,
            Hit::Battery,
            true,
            NoticeIcon::Battery(indicators.charge),
            battery_color,
        ),
        (
            indicators.update,
            Hit::Update,
            false,
            NoticeIcon::Installing,
            UPDATE_COLOR,
        ),
    ] {
        if !shown {
            continue;
        }
        let (cx, cy) = indicator_center(g, p, battery, indicators.update, shape);
        let s = g.scale;
        let [r, green, b] = color;
        paint.set_color_rgba8(
            r,
            green,
            b,
            if indicators.hovered == Some(hit) {
                65
            } else {
                28
            },
        );
        fill_rounded_rect(
            pixmap,
            &paint,
            cx - 10.0 * s,
            cy - 10.0 * s,
            20.0 * s,
            20.0 * s,
            6.0 * s,
        );
        paint.set_color_rgba8(r, green, b, 245);
        draw_notice_icon(pixmap, &paint, icon, cx, cy, 0.56 * s);
    }
}

/// Marca naranja integrada en el extremo izquierdo de la barrita.
pub fn draw_edge_battery_marker(pixmap: &mut Pixmap, scale: f32) {
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let [r, g, b] = BATTERY_COLOR;
    paint.set_color_rgba8(r, g, b, 245);
    if rest_style() != IslandStyle::Card {
        // En la píldora, un punto naranja en la esquina izquierda, dentro del contorno.
        let (x, y, _, _, _) = rest_pill(pixmap.width() as f32, scale);
        fill_circle(
            pixmap,
            &paint,
            x + MARK_INSET * scale,
            y + MARK_INSET * scale,
            MARK_RADIUS * scale,
        );
        return;
    }
    let x = (pixmap.width() as f32 - edge_strip_width(scale)) / 2.0;
    let h = (EDGE_STRIP_H * scale).round().max(2.0);
    fill_rounded_rect(pixmap, &paint, x + scale, 0.0, 7.0 * scale, h, h / 2.0);
}

/// Estado de la reproducción; `None` en `draw` = no hay música (sin botones ni indicador).
pub struct Controls {
    pub playing: bool,
    pub hovered: Option<Button>,
    /// El mouse está sobre la barra de progreso (se engrosa): en qué fracción y a qué tiempo
    /// saltaría con un clic, ya formateado.
    pub seek_hover: Option<(f32, String)>,
    /// Color de las barras de audio y del avance en el borde (tomado de la carátula).
    pub accent: [u8; 3],
    /// Fondo degradado de las tarjetas teñidas, de arriba a abajo (tomado de la carátula).
    pub tones: Option<[[u8; 3]; 2]>,
    /// Nivel de la barra de volumen, si el diseño la muestra.
    pub volume: f32,
    /// Fracción reproducida, o `None` si la app no informa el avance (no se dibuja la barra).
    pub progress: Option<f32>,
    /// (posición de la app mostrada, cantidad de apps con música): con 2 o más se dibujan
    /// puntos bajo la carátula.
    pub sessions: (usize, usize),
    /// El mouse está sobre la carátula y hay otra app a la que cambiar (se aclara).
    pub cover_hovered: bool,
    /// Botón recién pulsado y avance de su animación (0 a 1).
    pub pressed: Option<(Button, f32)>,
    /// Nivel real de cada barra (0 a 1, de graves a agudos) si se está escuchando el audio;
    /// `None` = la animación de siempre.
    pub levels: Option<[f32; 4]>,
    /// La letra fue activada por el usuario; resalta el botón correspondiente.
    pub lyrics_active: bool,
    /// Hay letra sincronizada confirmada para la canción actual.
    pub lyrics_available: bool,
    /// Reproducción aleatoria y repetición; `None` = la app no deja cambiarlas (sin botón).
    pub shuffle: Option<bool>,
    pub repeat: Option<crate::media::Repeat>,
}

/// Etiquetas de tiempo reproducido y restante, ya formateadas como minutos y segundos.
#[derive(Clone)]
pub struct TimeInfo {
    pub current: String,
    pub remaining: String,
}

/// Versos alrededor del actual para el carrusel, y mensaje de búsqueda o ausencia de letra.
#[derive(Clone)]
pub struct LyricsInfo {
    /// (distancia al verso que se canta, texto): -1 = anterior, 0 = actual, 1 = siguiente...
    /// Texto vacío = pausa sin letra (se dibuja una nota musical).
    pub lines: Vec<(i32, String)>,
    /// Cuánto le falta al carrusel para llegar a su sitio, en versos: positivo = va subiendo,
    /// negativo = va bajando, 0 = quieto.
    pub shift: f32,
    /// Hasta dónde va cantado el verso actual (unidades UTF-16 de su texto, con decimales);
    /// `None` antes del primer verso.
    pub sung: Option<f32>,
    pub status: Option<String>,
}

/// Zonas de texto en píxeles físicos que DirectWrite dibuja después del fondo.
pub struct LabelArea {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub alpha: f32,
    pub style: crate::text::LabelStyle,
    pub scroll: bool,
    /// Centrado en su caja (si no se desplaza); si no, alineado a la izquierda.
    pub centered: bool,
}

pub struct LayoutAreas {
    pub labels: Vec<LabelArea>,
    pub text: TextArea,
    pub time: Option<TimeArea>,
    pub lyrics: Option<LyricsArea>,
    pub seek: Option<SeekTip>,
}

/// Globo con el tiempo al que se saltaría, sobre el punto de la barra bajo el mouse.
pub struct SeekTip {
    /// Centro horizontal deseado y centro vertical de la barra.
    pub x: f32,
    pub bar_cy: f32,
    /// Límites horizontales: el globo no se sale de la isla.
    pub min_x: f32,
    pub max_x: f32,
    pub text: String,
    pub alpha: f32,
}

/// Posiciones y opacidad de los tiempos junto a la barra de progreso.
pub struct TimeArea {
    pub cur_x: f32,
    pub rem_x: f32,
    pub y: f32,
    pub current: String,
    pub remaining: String,
    pub alpha: f32,
}

/// Columna de letra sincronizada: límites, versos y opacidad de la transición.
pub struct LyricsArea {
    pub x: f32,
    pub w: f32,
    pub cy: f32,
    pub half_height: f32,
    /// Como en `LyricsInfo`.
    pub lines: Vec<(i32, String)>,
    pub shift: f32,
    pub sung: Option<f32>,
    pub status: Option<String>,
    pub alpha: f32,
    /// Versos grandes alineados a la izquierda que llenan la tarjeta, en vez del carrusel.
    pub tall: bool,
}

/// Carga de un dispositivo para dibujar su pila. `percent` = `None` si no la informa.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Charge {
    pub percent: Option<u8>,
    pub charging: bool,
}

impl Charge {
    /// Verde cargando, naranja con poca carga y gris claro el resto del tiempo.
    pub fn color(self) -> [u8; 3] {
        match self.percent {
            _ if self.charging => BATTERY_CHARGING_COLOR,
            Some(percent) if percent <= crate::battery::LOW_PERCENT => BATTERY_COLOR,
            _ => BATTERY_NORMAL_COLOR,
        }
    }
}

/// Ícono de un aviso del sistema.
#[derive(Clone, Copy, PartialEq)]
pub enum NoticeIcon {
    Music,
    Share,
    Mouse,
    Gamepad,
    Speaker,
    Device,
    Bluetooth,
    Wireless,
    Usb,
    /// Pila llena hasta donde llega la carga, con un rayo si está cargando.
    Battery(Charge),
    /// Salida de audio (audífonos, parlantes).
    Audio,
    Timer,
    /// Recordatorio de tomar agua.
    Water,
    /// Esperando la combinación del atajo nuevo.
    Keyboard,
    /// Documento: elegir archivos.
    File,
    /// Portapapeles: enviar lo copiado.
    Clipboard,
    /// Bandeja de entrada: lo recibido.
    Inbox,
    /// Portátil: el equipo al que se envía.
    Laptop,
    /// Flecha hacia una bandeja: soltar archivos.
    Download,
    /// Actualización: instalándose, instalada o fallida.
    Installing,
    Done,
    Failed,
    /// Chincheta: fijar la isla abierta.
    Pin,
    /// Flechas hacia una línea central: centrar en la pantalla.
    Center,
    /// Pantalla con su pie: una salida de audio por HDMI o DisplayPort.
    Monitor,
}

pub fn device_icon(kind: crate::battery::DeviceKind) -> NoticeIcon {
    use crate::battery::DeviceKind;
    match kind {
        DeviceKind::Mouse => NoticeIcon::Mouse,
        DeviceKind::Keyboard => NoticeIcon::Keyboard,
        DeviceKind::Headphones => NoticeIcon::Audio,
        DeviceKind::Speaker => NoticeIcon::Speaker,
        DeviceKind::Gamepad => NoticeIcon::Gamepad,
        DeviceKind::Unknown => NoticeIcon::Device,
    }
}

/// Aviso que ocupa la isla expandida: ícono a la izquierda y textos (los dibuja DirectWrite).
pub struct Notice {
    pub icon: NoticeIcon,
    pub color: [u8; 3],
}

/// Duración de la animación al pulsar un botón.
pub const PRESS_SECS: f32 = 0.35;

/// Tamaño del ícono pulsado: se encoge al 80 %, rebota un poco por encima y se asienta.
fn press_scale(t: f32) -> f32 {
    let u = t.clamp(0.0, 1.0);
    1.0 - 0.2 * (1.0 - u).powi(2) * (3.0 * std::f32::consts::PI * u).cos()
}

/// Dónde van título y artista (píxeles físicos): columna horizontal, centro vertical de la
/// fila y opacidad.
pub struct TextArea {
    pub x: f32,
    pub w: f32,
    pub cy: f32,
    pub alpha: f32,
}

/// Forma de la isla flotante para un progreso dado, en píxeles físicos.
struct Geometry {
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    r: f32,
    /// Opacidad del contenido: aparece al final de la expansión.
    alpha: f32,
    scale: f32,
    player: Player,
}

impl Geometry {
    /// Centro vertical de la isla.
    fn cy(&self) -> f32 {
        self.y0 + self.h / 2.0
    }

    fn x1(&self) -> f32 {
        self.x0 + self.w
    }

    /// Carátula de la isla expandida: (x, y, lado).
    fn cover_rect(&self) -> (f32, f32, f32) {
        let s = self.scale;
        let (x, y, side, _) = self.player.cover;
        (self.x0 + x * s, self.y0 + y * s, side * s)
    }

    /// Barra de progreso: (x, centro vertical, ancho).
    fn progress_bar(&self) -> (f32, f32, f32) {
        let s = self.scale;
        let (x, cy, w) = self.player.progress;
        let bar_x = self.x0 + x * s;
        let bar_w = w * s;
        let bar_cy = self.y0 + cy * s;
        (bar_x, bar_cy, bar_w.max(10.0 * s))
    }

    /// Barra de volumen: (x, centro vertical, ancho), si el diseño la tiene.
    fn volume_bar(&self) -> Option<(f32, f32, f32)> {
        let s = self.scale;
        let (x, cy, w) = self.player.volume?;
        Some((self.x0 + x * s, self.y0 + cy * s, w * s))
    }

    /// Opacidad de algo cuyo borde inferior lógico es `bottom`: mientras la tarjeta crece, lo
    /// que todavía no cabe no se ve. El resto de los diseños se dibuja entero.
    fn fits(&self, bottom: f32) -> f32 {
        if style().tinted() {
            self.alpha * ((self.h / self.scale - bottom) / 10.0).clamp(0.0, 1.0)
        } else {
            self.alpha
        }
    }
}

/// `presence`: 1 = en su sitio flotando a `TOP_GAP` del borde superior; 0 = escondida por encima del borde.
/// `lyrics_p`: 1 = ancho completo con letra sincronizada; 0 = ancho compacto sólo reproductor.
/// `notice_p`: 1 = forma de aviso (`NOTICE`), que reemplaza a la de la música mientras dura.
/// Al aparecer baja desde arriba con rebote del resorte y queda flotando sin tocar el techo.
fn geometry(max_w: f32, max_h: f32, scale: f32, p: f32, presence: f32, shape: Shape) -> Geometry {
    let p = p.clamp(-0.1, 1.1);
    let lerp = |a: f32, b: f32| a + (b - a) * p;
    let (expanded_w, expanded_h) = expanded_size(shape);
    let rest = resting();
    let w = (lerp(rest.0, expanded_w) * scale).clamp(1.0, max_w);
    let h = lerp(rest.1, expanded_h) * scale;
    let (rest_gap, open_gap) = gaps();
    let gap = (rest_gap + (open_gap - rest_gap) * p.clamp(0.0, 1.0)) * scale;

    // Lo que queda por encima de y = 0 no se dibuja: así entra y sale por el borde superior.
    // Al posarse (presence = 1.0), y0 queda exactamente en `gap` (separada del techo, flotando).
    // El notch va pegado al borde: el rebote al aparecer no lo despega (quedaba un hueco arriba
    // hasta que el resorte se asentaba).
    let max_presence = if style() == IslandStyle::Notch {
        1.0
    } else {
        1.1
    };
    let y0 = gap - (1.0 - presence.clamp(-0.1, max_presence)) * (h + gap);
    let h = h.clamp(1.0, (max_h - y0).max(1.0));

    Geometry {
        x0: (max_w - w) / 2.0,
        y0,
        w,
        h,
        r: (lerp(rest.2, open_radius(shape)) * scale).clamp(0.0, (w / 2.0).min(h / 2.0)),
        alpha: content_alpha(p, shape),
        scale,
        player: player(shape),
    }
}

/// Contorno exacto para recortar el fondo compuesto, sin incluir controles ni márgenes.
pub fn backdrop_geometry(
    max_w: f32,
    max_h: f32,
    scale: f32,
    p: f32,
    presence: f32,
    shape: Shape,
) -> (f32, f32, f32, f32, f32) {
    let g = geometry(max_w, max_h, scale, p, presence, shape);
    (g.x0, g.y0, g.w, g.h, g.r)
}

/// Tamaño lógico de la isla expandida (ancho, alto) según la página y el aviso.
fn expanded_size(shape: Shape) -> (f32, f32) {
    let n = shape.notice.clamp(-0.1, 1.1);
    let toward_notice = |page: f32, notice: f32| page + (notice - page) * n;
    let height = if shape.share {
        crate::workspace::page_height(crate::workspace::Page::Share)
    } else if shape.timer {
        crate::workspace::page_height(crate::workspace::Page::Timer)
    } else if shape.empty_music {
        crate::workspace::page_height(crate::workspace::Page::Music)
    } else {
        let player = player(shape);
        player.compact_h + player.lyrics.1 * shape.lyrics.clamp(-0.1, 1.15)
    };
    (
        toward_notice(open_width(shape), NOTICE.0),
        toward_notice(height, NOTICE.1),
    )
}

/// Rectángulo (x0, y0, x1, y1, píxeles físicos) donde `draw` puede pintar algo en este cuadro:
/// la isla con un margen para lo que asoma de ella (el recorte de
/// la letra). Fuera de él la ventana queda transparente, así que basta con limpiar, copiar y
/// mandar a Windows esta zona: en reposo es una parte mínima de la ventana.
pub fn bounds(
    max_w: f32,
    max_h: f32,
    scale: f32,
    p: f32,
    presence: f32,
    shape: Shape,
) -> (f32, f32, f32, f32) {
    let g = geometry(max_w, max_h, scale, p, presence, shape);
    // Las orejas del notch asoman a los lados de la forma.
    let margin = if style() == IslandStyle::Notch {
        (NOTCH_EAR.1 + 4.0) * scale
    } else {
        8.0 * scale
    };
    let (mut x0, mut x1, mut y1) = (g.x0, g.x1(), g.y0 + g.h);
    // Mientras se expande o se encoge, el contenido (botones, tiempos, letra) se ubica como
    // en la isla expandida y se desvanece: asoma fuera de la isla, que es más chico.
    // La zona lo cubre entero, si no quedarían restos de esos cuadros al encogerse.
    if g.alpha > 0.0 {
        let (w, mut h) = expanded_size(shape);
        if shape.notice < 1.0 && shape.player() {
            h = h.max(player(shape).compact_h);
        }
        let (w, h) = (w * OVERSHOOT * scale, h * OVERSHOOT * scale);
        x0 = x0.min((max_w - w) / 2.0);
        x1 = x1.max(g.x0 + w);
        y1 = y1.max(g.y0 + h);
    }
    (x0 - margin, g.y0 - margin, x1 + margin, y1 + margin)
}

/// Como `bounds`, para la línea del borde superior y sus indicadores.
pub fn edge_strip_bounds(max_w: f32, scale: f32, _battery_low: bool) -> (f32, f32, f32, f32) {
    if rest_style() != IslandStyle::Card {
        let (x, y, w, h, _) = rest_pill(max_w, scale);
        let margin = (NOTCH_EAR.0 + 2.0) * scale;
        return (x - margin, 0.0, x + w + margin, y + h + 2.0 * scale);
    }
    let w = edge_strip_width(scale);
    let x = (max_w - w) / 2.0;
    (x - 2.0 * scale, 0.0, x + w + 2.0 * scale, 5.0 * scale)
}

/// Borde inferior en píxeles físicos; debajo se coloca el proyector de la letra.
/// `shape` = (`lyrics_p`, `notice_p`), como en `geometry`.
pub fn bottom(max_w: f32, max_h: f32, scale: f32, p: f32, presence: f32, shape: Shape) -> f32 {
    let g = geometry(max_w, max_h, scale, p, presence, shape);
    g.y0 + g.h
}

/// Columna del título a la derecha de la carátula: (x, ancho). Termina antes de las barras
/// de audio.
fn text_column(g: &Geometry, s: f32) -> (f32, f32) {
    let (left, _, right) = g.player.text;
    let x = g.x0 + left * s;
    let w = (right - left) * s;
    (x, w.max(0.0))
}

/// Centros de los botones, centrados bajo la barra de progreso: aleatorio, anterior,
/// reproducir, siguiente y repetir; el de la letra va solo, contra el borde derecho.
/// `modes` = (hay botón de aleatorio, hay botón de repetir): depende de la app que suena.
fn button_centers(
    g: &Geometry,
    s: f32,
    lyrics_available: bool,
    modes: (bool, bool),
) -> impl Iterator<Item = (Button, f32, f32)> {
    let player = g.player;
    let cy = g.y0 + player.buttons_cy * s;
    let center = g.x0 + player.w / 2.0 * s;
    let x = |offset: f32| center + offset * s;
    let (step, mode) = player.gaps;
    [
        (Button::Shuffle, x(-mode), cy),
        (Button::Prev, x(-step), cy),
        (Button::PlayPause, x(0.0), cy),
        (Button::Next, x(step), cy),
        (Button::Repeat, x(mode), cy),
        match player.lyrics_at {
            Some((x, y)) => (Button::Lyrics, g.x0 + x * s, g.y0 + y * s),
            None => (
                Button::Lyrics,
                g.x0 + (player.w - EDGE - BUTTON_RADIUS) * s,
                cy,
            ),
        },
    ]
    .into_iter()
    .filter(move |(button, _, _)| match button {
        Button::Lyrics => lyrics_available && player.lyrics_button,
        Button::Shuffle => modes.0 && player.modes,
        Button::Repeat => modes.1 && player.modes,
        _ => true,
    })
}

/// Qué hay bajo el punto (x, y) de la ventana, solo si el contenido ya se ve por completo.
/// `seekable` = la barra de progreso está visible; `switchable` = hay otra app a la que cambiar;
/// `updatable` = se muestra el botón de actualización; `modes` = hay botón de aleatorio y de
/// repetir.
#[allow(clippy::too_many_arguments)]
pub fn hit_test(
    max_w: f32,
    max_h: f32,
    scale: f32,
    p: f32,
    presence: f32,
    shape: Shape,
    seekable: bool,
    switchable: bool,
    updatable: bool,
    lyrics_available: bool,
    modes: (bool, bool),
    x: f32,
    y: f32,
) -> Option<Hit> {
    let g = geometry(max_w, max_h, scale, p, presence, shape);
    if g.alpha < 1.0 {
        return None;
    }
    if updatable {
        if let Some(hit) = indicator_hit_test(
            max_w,
            max_h,
            scale,
            p,
            presence,
            shape,
            Indicators {
                update: true,
                ..Indicators::default()
            },
            x,
            y,
        ) {
            return Some(hit);
        }
    }
    if switchable {
        let (cx, cy, size) = g.cover_rect();
        if x >= cx && x <= cx + size && y >= cy && y <= cy + size {
            return Some(Hit::Cover);
        }
    }
    if let Some((bx, by, bw)) = g.volume_bar() {
        let margin = 6.0 * scale;
        if (y - by).abs() <= VOLUME_HIT * scale && x >= bx - margin && x <= bx + bw + margin {
            return Some(Hit::Volume(((x - bx) / bw.max(1.0)).clamp(0.0, 1.0)));
        }
    }
    if seekable && g.player.seek {
        let (bx, by, bw) = g.progress_bar();
        let margin = 4.0 * scale;
        if (y - by).abs() <= PROGRESS_HIT * scale && x >= bx - margin && x <= bx + bw + margin {
            return Some(Hit::Seek(((x - bx) / bw.max(1.0)).clamp(0.0, 1.0)));
        }
    }
    button_centers(&g, scale, lyrics_available, modes)
        .find(|&(button, bx, by)| {
            let r = match button {
                Button::PlayPause => g.player.play_r,
                Button::Shuffle | Button::Repeat => MODE_RADIUS,
                _ => BUTTON_RADIUS,
            } * scale;
            (x - bx).powi(2) + (y - by).powi(2) <= r * r
        })
        .map(|(b, _, _)| Hit::Button(b))
}

/// Fracción de la canción bajo la `x` del mouse al arrastrar la barra de progreso, aunque el
/// mouse ya no esté encima de ella (se queda en los extremos).
pub fn seek_fraction(
    max_w: f32,
    max_h: f32,
    scale: f32,
    p: f32,
    presence: f32,
    shape: Shape,
    x: f32,
) -> f32 {
    let g = geometry(max_w, max_h, scale, p, presence, shape);
    let (bx, _, bw) = g.progress_bar();
    ((x - bx) / bw.max(1.0)).clamp(0.0, 1.0)
}

/// Nivel de volumen bajo la `x` del mouse al arrastrar su barra, como `seek_fraction`.
pub fn volume_fraction(
    max_w: f32,
    max_h: f32,
    scale: f32,
    p: f32,
    presence: f32,
    shape: Shape,
    x: f32,
) -> Option<f32> {
    let g = geometry(max_w, max_h, scale, p, presence, shape);
    let (bx, _, bw) = g.volume_bar()?;
    Some(((x - bx) / bw.max(1.0)).clamp(0.0, 1.0))
}

/// Opacidad del fondo teñido sobre el desenfoque, arriba y abajo: deja ver algo del escritorio
/// sin que el texto blanco se pierda sobre una ventana clara.
const TINT_ALPHA: [f32; 2] = [186.0, 214.0];

/// Relleno de las tarjetas teñidas: degradado de la carátula. `notice` = cuánto se acercó a la
/// forma de aviso, que lleva el fondo liso `plain` (color y opacidad).
fn tinted_shader(
    g: &Geometry,
    tones: [[u8; 3]; 2],
    translucent: bool,
    notice: f32,
    (plain, plain_alpha): ([u8; 3], u8),
) -> Option<Shader<'static>> {
    let notice = notice.clamp(0.0, 1.0);
    let mix = |a: f32, b: f32| (a + (b - a) * notice) as u8;
    let stop = |i: usize| {
        let [r, g, b]: [u8; 3] =
            std::array::from_fn(|c| mix(f32::from(tones[i][c]), f32::from(plain[c])));
        let alpha = if translucent { TINT_ALPHA[i] } else { 255.0 };
        Color::from_rgba8(r, g, b, mix(alpha, f32::from(plain_alpha)))
    };
    LinearGradient::new(
        Point::from_xy(g.x0 + g.w * 0.3, g.y0),
        Point::from_xy(g.x0 + g.w * 0.7, g.y0 + g.h),
        vec![
            GradientStop::new(0.0, stop(0)),
            GradientStop::new(1.0, stop(1)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    )
}

/// Dibuja la isla con progreso `p` (0 = línea, 1 = expandida; puede pasarse un poco por el rebote).
/// `presence` = cuánto ha entrado en pantalla (ver `geometry`). `t` = segundos, para animar
/// las barras de audio. `shape` = (`lyrics_p`, `notice_p`), como en `geometry`.
/// Devuelve dónde dibujar el texto, o `None` si el contenido aún no se ve.
/// No limpia el `pixmap`: quien llama deja transparente al menos la zona de `bounds` (y la
/// del cuadro anterior), así no se recorre la ventana entera en cada cuadro.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    pixmap: &mut Pixmap,
    scale: f32,
    p: f32,
    presence: f32,
    shape: Shape,
    controls: Option<Controls>,
    indicators: Indicators,
    notice: Option<(&Notice, f32)>,
    cover: Option<&Pixmap>,
    app_icon: Option<&Pixmap>,
    t: f32,
    time_info: Option<TimeInfo>,
    lyrics_info: Option<LyricsInfo>,
    translucent: bool,
    color: crate::settings::IslandColor,
    page: crate::workspace::Page,
) -> Option<LayoutAreas> {
    let g = geometry(
        pixmap.width() as f32,
        pixmap.height() as f32,
        scale,
        p,
        presence,
        shape,
    );
    // Mientras la isla pasa de la forma de aviso a la de la música, el reproductor espera a
    // que haya lugar para él (no se sale de la isla).
    let g = match notice {
        Some(_) => g,
        None => Geometry {
            alpha: g.alpha * (1.0 - shape.notice.clamp(0.0, 1.0)),
            ..g
        },
    };
    let lyrics_p = shape.lyrics;
    let s = scale;

    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };

    let style = style();
    let tinted = tinted_player(shape);
    // Todos los diseños llevan el color elegido; solo la tarjeta deja ver lo de atrás.
    let [r, g_color, b] = color.body();
    let alpha = if translucent && !style.opaque() {
        140
    } else {
        255
    };
    paint.set_color_rgba8(r, g_color, b, alpha);
    if style == IslandStyle::Notch {
        // Las orejas crecen al abrirse, con la forma.
        let ear = (NOTCH_EAR.0 + (NOTCH_EAR.1 - NOTCH_EAR.0) * p.clamp(0.0, 1.0)) * s;
        if let Some(path) = notch_path(g.x0, g.y0, g.w, g.h, g.r, ear) {
            pixmap.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    } else {
        if tinted {
            let tones = controls
                .as_ref()
                .and_then(|c| c.tones)
                .unwrap_or_else(|| color.tones());
            let plain = ([r, g_color, b], alpha);
            if let Some(shader) = tinted_shader(&g, tones, translucent, shape.notice, plain) {
                paint.shader = shader;
            }
        }
        fill_rounded_rect(pixmap, &paint, g.x0, g.y0, g.w, g.h, g.r);
    }
    // El notch no lleva borde: se funde con el de la pantalla.
    let [r, g_color, b] = color.blend(255, 48);
    let border_alpha = match style {
        IslandStyle::Notch => 0,
        IslandStyle::Bubble => 30,
        _ if translucent => 34,
        _ => 38,
    };
    paint.set_color_rgba8(r, g_color, b, border_alpha);
    if border_alpha > 0 {
        if let Some(border) = rounded_rect_path(
            g.x0 + 0.5,
            g.y0 + 0.5,
            (g.w - 1.0).max(1.0),
            (g.h - 1.0).max(1.0),
            (g.r - 0.5).max(0.0),
        ) {
            stroke_path(pixmap, &paint, &border, 1.0);
        }
    }

    if notice.is_none() {
        draw_indicators(pixmap, &g, p, indicators, shape);
    }

    if g.alpha <= 0.0 {
        return None;
    }

    // Aviso del sistema
    if let Some(n) = notice {
        let text_area = draw_notice(pixmap, &g, n.0, n.1);
        return Some(LayoutAreas {
            labels: Vec::new(),
            text: text_area,
            time: None,
            lyrics: None,
            seek: None,
        });
    }

    // Compartir, el temporizador y la música sin nada sonando los dibuja `workspace` entero.
    if page != crate::workspace::Page::Music || shape.empty_music {
        return Some(LayoutAreas {
            labels: Vec::new(),
            text: TextArea {
                x: g.x0,
                w: 0.0,
                cy: g.cy(),
                alpha: 0.0,
            },
            time: None,
            lyrics: None,
            seek: None,
        });
    }
    // Panel izquierdo: carátula de la canción
    let player = g.player;
    let cover_radius = player.cover.3 * s;
    let (cover_x, cover_y, size) = g.cover_rect();
    let cover_alpha = g.fits(player.cover.1 + player.cover.2);
    draw_cover(
        pixmap,
        cover,
        cover_x,
        cover_y,
        size,
        cover_radius,
        cover_alpha,
    );

    if let Some(c) = &controls {
        if player.bars {
            draw_bars(
                pixmap,
                g.x0 + player.bars_x * s,
                g.y0 + player.text.1 * s,
                s,
                c,
                t,
                g.alpha,
            );
        }
        let (index, count) = c.sessions;
        if c.cover_hovered && count > 1 {
            paint.set_color_rgba8(255, 255, 255, (cover_alpha * 40.0) as u8);
            fill_rounded_rect(pixmap, &paint, cover_x, cover_y, size, size, cover_radius);
        }
        if let Some(icon) = app_icon.filter(|_| player.badge) {
            draw_app_badge(pixmap, icon, cover_x + size, cover_y + size, s, g.alpha);
        }
        if count > 1 && player.dots {
            draw_session_dots(pixmap, &g, index, count);
        }
    }

    // Botones de control
    let mut seek = None;
    if let Some(c) = &controls {
        let modes = (c.shuffle.is_some(), c.repeat.is_some());
        for (button, cx, cy) in button_centers(&g, s, c.lyrics_available, modes) {
            let alpha = if tinted {
                let extras = match button {
                    Button::Shuffle | Button::Repeat => player.extras,
                    _ => 1.0,
                };
                extras * g.fits((cy - g.y0) / s + 18.0)
            } else {
                g.alpha * ((g.y0 + g.h - cy) / s - 26.0).clamp(0.0, 7.0) / 7.0
            };
            match c.pressed {
                Some((pressed, t)) if pressed == button => {
                    paint.set_color_rgba8(255, 255, 255, (alpha * 70.0 * (1.0 - t)) as u8);
                    fill_circle(pixmap, &paint, cx, cy, BUTTON_RADIUS * s * (0.9 + 0.6 * t));
                    let k = press_scale(t);
                    draw_button(pixmap, button, c, cx, cy, s * k, alpha, color);
                }
                _ => draw_button(pixmap, button, c, cx, cy, s, alpha, color),
            }
        }
        if let Some(volume) = player.volume {
            draw_volume_bar(pixmap, &g, volume, c.volume, color);
        }
        if let Some(progress) = c.progress.filter(|_| player.seek) {
            draw_progress(pixmap, &g, c.seek_hover.is_some(), progress, color);
            if let Some((fraction, label)) = &c.seek_hover {
                // Punto donde caería el salto; el tiempo lo escribe DirectWrite encima.
                let (bar_x, bar_cy, bar_w) = g.progress_bar();
                let x = bar_x + bar_w * fraction.clamp(0.0, 1.0);
                paint.set_color_rgba8(255, 255, 255, (g.alpha * 255.0) as u8);
                fill_circle(pixmap, &paint, x, bar_cy, 5.0 * s);
                seek = Some(SeekTip {
                    x,
                    bar_cy,
                    min_x: g.x0 + 8.0 * s,
                    max_x: g.x1() - 8.0 * s,
                    text: label.clone(),
                    alpha: g.alpha,
                });
            }
        }
    }

    // Áreas de texto: título/artista
    let (text_x, text_w) = text_column(&g, s);
    let title_area = TextArea {
        x: text_x,
        w: text_w,
        cy: g.y0 + player.text.1 * s,
        alpha: player.text_alpha * g.fits(player.text.1 + 20.0),
    };

    // Áreas de texto: tiempos
    let time_area = time_info.filter(|_| player.seek).map(|ti| TimeArea {
        cur_x: g.x0 + player.time.0 * s,
        rem_x: g.x0 + player.time.1 * s,
        y: g.y0 + player.time.2 * s,
        current: ti.current,
        remaining: ti.remaining,
        alpha: player.extras * g.fits(player.time.2 + 16.0),
    });

    // Áreas de texto: letras a la derecha cuando hay letra disponible
    let lyrics_area = if lyrics_p > 0.01 {
        lyrics_info.and_then(|li| {
            if li.lines.is_empty() && li.status.is_none() {
                None
            } else {
                // Debajo de los controles, separada por una línea fina; mientras la isla
                // crece, el recorte llega solo hasta su borde inferior.
                let alpha = g.alpha * ((lyrics_p - 0.4) / 0.6).clamp(0.0, 1.0);
                let (top, extra, half) = player.lyrics;
                if tinted {
                    // Entre la cabecera y los controles, cuando la carátula ya dejó el lugar.
                    let alpha = g.alpha * ((lyrics_p - 0.75) / 0.25).clamp(0.0, 1.0);
                    let (y0, y1) = (g.y0 + top * s, g.y0 + g.h - LYRICS_FOOTER * s);
                    return Some(LyricsArea {
                        x: g.x0 + 18.0 * s,
                        w: (player.w - 36.0) * s,
                        cy: (y0 + y1) / 2.0,
                        half_height: ((y1 - y0) / 2.0).max(0.0),
                        lines: li.lines,
                        shift: li.shift,
                        sung: li.sung,
                        status: li.status,
                        alpha,
                        tall: true,
                    });
                }
                let cy = g.y0 + (top + extra / 2.0 - 2.0) * s;
                let room = g.y0 + g.h - 6.0 * s - cy;
                if player.divider {
                    paint.set_color_rgba8(255, 255, 255, (alpha * 22.0) as u8);
                    fill_rounded_rect(
                        pixmap,
                        &paint,
                        g.x0 + EDGE * s,
                        g.y0 + (top - 6.0) * s,
                        (player.w - 2.0 * EDGE) * s,
                        s,
                        0.5 * s,
                    );
                }
                Some(LyricsArea {
                    x: g.x0 + (EDGE + 8.0) * s,
                    w: (player.w - 2.0 * EDGE - 16.0) * s,
                    cy,
                    half_height: room.clamp(0.0, half * s),
                    lines: li.lines,
                    shift: li.shift,
                    sung: li.sung,
                    status: li.status,
                    alpha,
                    tall: false,
                })
            }
        })
    } else {
        None
    };

    Some(LayoutAreas {
        labels: Vec::new(),
        text: title_area,
        time: time_area,
        lyrics: lyrics_area,
        seek,
    })
}

/// Aviso: ícono en un recuadro teñido donde va la carátula. Devuelve el espacio para los textos, que llega hasta el borde derecho (no hay botones).
/// `text_w`: ancho del texto más largo (píxeles físicos), para centrar ícono y texto juntos
/// en la isla; en vertical van al centro (los avisos no tienen barra de progreso debajo).
fn draw_notice(pixmap: &mut Pixmap, g: &Geometry, n: &Notice, text_w: f32) -> TextArea {
    draw_notice_content(pixmap, g, n, text_w, 1.0)
}

/// Tarjeta independiente con el mismo contenido del aviso, en una fila más baja.
pub fn draw_notice_card(
    pixmap: &mut Pixmap,
    scale: f32,
    notice: &Notice,
    text_w: f32,
    color: crate::settings::IslandColor,
) -> LayoutAreas {
    let g = Geometry {
        x0: 0.0,
        y0: 0.0,
        w: pixmap.width() as f32,
        h: pixmap.height() as f32,
        r: 16.0 * scale,
        alpha: 1.0,
        scale,
        player: CARD_PLAYER,
    };
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let [r, green, b] = color.body();
    paint.set_color_rgba8(r, green, b, 250);
    fill_rounded_rect(pixmap, &paint, g.x0, g.y0, g.w, g.h, g.r);
    if let Some(path) = rounded_rect_path(0.5, 0.5, g.w - 1.0, g.h - 1.0, g.r) {
        paint.set_color_rgba8(255, 255, 255, 36);
        stroke_path(pixmap, &paint, &path, 1.0);
    }
    LayoutAreas {
        labels: Vec::new(),
        text: draw_notice_content(pixmap, &g, notice, text_w, 0.8),
        time: None,
        lyrics: None,
        seek: None,
    }
}

fn draw_notice_content(
    pixmap: &mut Pixmap,
    g: &Geometry,
    n: &Notice,
    text_w: f32,
    icon_scale: f32,
) -> TextArea {
    let s = g.scale;
    let size = NOTICE_ICON.1 * s * icon_scale;
    let gap = 10.0 * s;
    let margin = NOTICE_ICON.0 * s;
    // Lo que cabe del texto entre los márgenes; si no cabe entero, se desplaza (marquee).
    let room = (g.w - 2.0 * margin - size - gap).max(0.0);
    let text_w = text_w.min(room);
    let x = g.x0 + (g.w - (size + gap + text_w)) / 2.0;
    let y = g.cy() - size / 2.0;
    let [r, gr, b] = n.color;
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color_rgba8(r, gr, b, (g.alpha * 46.0) as u8);
    fill_rounded_rect(
        pixmap,
        &paint,
        x,
        y,
        size,
        size,
        NOTICE_ICON.2 * s * icon_scale,
    );
    paint.set_color_rgba8(r, gr, b, (g.alpha * 255.0) as u8);
    draw_notice_icon(
        pixmap,
        &paint,
        n.icon,
        x + size / 2.0,
        y + size / 2.0,
        s * icon_scale,
    );
    TextArea {
        x: x + size + gap,
        // Un píxel de más: el ancho medido tiene decimales y el recorte no debe comerse la
        // última letra.
        w: text_w + 1.0,
        cy: g.cy(),
        alpha: g.alpha,
    }
}

/// Íconos de línea, de unos 20 px lógicos, centrados en (cx, cy).
pub(crate) fn draw_notice_icon(
    pixmap: &mut Pixmap,
    paint: &Paint,
    icon: NoticeIcon,
    cx: f32,
    cy: f32,
    s: f32,
) {
    let line = 1.8 * s;
    match icon {
        NoticeIcon::Music => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 3.0 * s, cy + 5.0 * s);
            pb.line_to(cx - 3.0 * s, cy - 6.0 * s);
            pb.line_to(cx + 7.0 * s, cy - 8.0 * s);
            pb.line_to(cx + 7.0 * s, cy + 3.0 * s);
            stroke(pixmap, paint, pb, line);
            fill_circle(pixmap, paint, cx - 5.5 * s, cy + 5.0 * s, 3.0 * s);
            fill_circle(pixmap, paint, cx + 4.5 * s, cy + 3.0 * s, 3.0 * s);
        }
        NoticeIcon::Bluetooth => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.0 * s, cy - 5.0 * s);
            pb.line_to(cx + 5.0 * s, cy + 5.0 * s);
            pb.line_to(cx, cy + 10.0 * s);
            pb.line_to(cx, cy - 10.0 * s);
            pb.line_to(cx + 5.0 * s, cy - 5.0 * s);
            pb.line_to(cx - 5.0 * s, cy + 5.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Share => {
            let nodes = [(-7.0, 0.0), (6.0, -7.0), (6.0, 7.0)];
            let mut path = PathBuilder::new();
            path.move_to(cx + 6.0 * s, cy - 7.0 * s);
            path.line_to(cx - 7.0 * s, cy);
            path.line_to(cx + 6.0 * s, cy + 7.0 * s);
            stroke(pixmap, paint, path, line);
            for (x, y) in nodes {
                fill_circle(pixmap, paint, cx + x * s, cy + y * s, 3.0 * s);
            }
        }
        NoticeIcon::Wireless => {
            let mut pb = PathBuilder::new();
            for (radius, y) in [(9.0, -3.5), (6.0, 0.0), (3.0, 3.5)] {
                pb.move_to(cx - radius * s, cy + y * s);
                pb.quad_to(cx, cy + (y - radius) * s, cx + radius * s, cy + y * s);
            }
            stroke(pixmap, paint, pb, line);
            fill_circle(pixmap, paint, cx, cy + 7.0 * s, 1.3 * s);
        }
        NoticeIcon::Usb => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy + 8.5 * s);
            pb.line_to(cx, cy - 8.0 * s);
            pb.move_to(cx - 2.8 * s, cy - 5.5 * s);
            pb.line_to(cx, cy - 8.5 * s);
            pb.line_to(cx + 2.8 * s, cy - 5.5 * s);
            pb.move_to(cx, cy + 4.5 * s);
            pb.line_to(cx - 5.0 * s, cy + s);
            pb.line_to(cx - 5.0 * s, cy - 2.0 * s);
            pb.move_to(cx, cy + s);
            pb.line_to(cx + 5.0 * s, cy - 2.5 * s);
            pb.line_to(cx + 5.0 * s, cy - 5.0 * s);
            stroke(pixmap, paint, pb, line);
            fill_circle(pixmap, paint, cx, cy + 8.0 * s, 1.8 * s);
        }
        NoticeIcon::Mouse => {
            if let Some(body) =
                rounded_rect_path(cx - 7.0 * s, cy - 10.0 * s, 14.0 * s, 21.0 * s, 7.0 * s)
            {
                stroke_path(pixmap, paint, &body, line);
            }
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 6.0 * s, cy - 3.0 * s);
            pb.line_to(cx + 6.0 * s, cy - 3.0 * s);
            pb.move_to(cx, cy - 7.0 * s);
            pb.line_to(cx, cy - 4.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Gamepad => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 5.0 * s, cy - 6.0 * s);
            pb.line_to(cx + 5.0 * s, cy - 6.0 * s);
            pb.cubic_to(
                cx + 10.0 * s,
                cy - 6.0 * s,
                cx + 10.0 * s,
                cy + 2.0 * s,
                cx + 11.0 * s,
                cy + 6.0 * s,
            );
            pb.cubic_to(
                cx + 11.0 * s,
                cy + 11.0 * s,
                cx + 5.0 * s,
                cy + 4.0 * s,
                cx + 3.0 * s,
                cy + 4.0 * s,
            );
            pb.line_to(cx - 3.0 * s, cy + 4.0 * s);
            pb.cubic_to(
                cx - 5.0 * s,
                cy + 4.0 * s,
                cx - 11.0 * s,
                cy + 11.0 * s,
                cx - 11.0 * s,
                cy + 6.0 * s,
            );
            pb.cubic_to(
                cx - 10.0 * s,
                cy + 2.0 * s,
                cx - 10.0 * s,
                cy - 6.0 * s,
                cx - 5.0 * s,
                cy - 6.0 * s,
            );
            pb.close();
            stroke(pixmap, paint, pb, line);
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 7.0 * s, cy - 1.0 * s);
            pb.line_to(cx - 2.0 * s, cy - 1.0 * s);
            pb.move_to(cx - 4.5 * s, cy - 3.5 * s);
            pb.line_to(cx - 4.5 * s, cy + 1.5 * s);
            stroke(pixmap, paint, pb, line);
            fill_circle(pixmap, paint, cx + 4.0 * s, cy + 0.5 * s, 1.2 * s);
            fill_circle(pixmap, paint, cx + 7.0 * s, cy - 2.5 * s, 1.2 * s);
        }
        NoticeIcon::Speaker => {
            if let Some(body) =
                rounded_rect_path(cx - 8.0 * s, cy - 10.0 * s, 16.0 * s, 20.0 * s, 2.5 * s)
            {
                stroke_path(pixmap, paint, &body, line);
            }
            if let Some(circle) = PathBuilder::from_circle(cx, cy + 3.0 * s, 4.0 * s) {
                stroke_path(pixmap, paint, &circle, line);
            }
            fill_circle(pixmap, paint, cx, cy - 5.0 * s, 1.6 * s);
        }
        NoticeIcon::Device => {
            if let Some(body) =
                rounded_rect_path(cx - 6.5 * s, cy - 10.0 * s, 13.0 * s, 20.0 * s, 2.5 * s)
            {
                stroke_path(pixmap, paint, &body, line);
            }
            fill_circle(pixmap, paint, cx, cy + 6.0 * s, 1.2 * s);
        }
        NoticeIcon::Battery(charge) => {
            if let Some(body) =
                rounded_rect_path(cx - 10.0 * s, cy - 6.0 * s, 18.0 * s, 12.0 * s, 2.0 * s)
            {
                stroke_path(pixmap, paint, &body, line);
            }
            fill_rounded_rect(
                pixmap,
                paint,
                cx + 9.0 * s,
                cy - 2.5 * s,
                2.0 * s,
                5.0 * s,
                s,
            );
            match charge.percent {
                Some(percent) => {
                    // Nunca del todo vacía: con 0 % queda un hilo.
                    let fill = 14.0 * f32::from(percent.min(100)) / 100.0;
                    fill_rounded_rect(
                        pixmap,
                        paint,
                        cx - 8.0 * s,
                        cy - 4.0 * s,
                        fill.max(1.4) * s,
                        8.0 * s,
                        s,
                    );
                }
                // Sin lectura: una raya, que no se confunda con una pila vacía.
                None if !charge.charging => {
                    fill_rounded_rect(pixmap, paint, cx - 4.0 * s, cy - s, 6.0 * s, 2.0 * s, s);
                }
                None => {}
            }
            if charge.charging {
                draw_bolt(pixmap, paint, cx - s, cy, s);
            }
        }
        NoticeIcon::Audio => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 8.0 * s, cy + 3.0 * s);
            pb.line_to(cx - 8.0 * s, cy - 1.0 * s);
            pb.cubic_to(
                cx - 8.0 * s,
                cy - 11.0 * s,
                cx + 8.0 * s,
                cy - 11.0 * s,
                cx + 8.0 * s,
                cy - 1.0 * s,
            );
            pb.line_to(cx + 8.0 * s, cy + 3.0 * s);
            stroke(pixmap, paint, pb, line);
            fill_rounded_rect(pixmap, paint, cx - 10.0 * s, cy, 5.0 * s, 9.0 * s, 2.0 * s);
            fill_rounded_rect(pixmap, paint, cx + 5.0 * s, cy, 5.0 * s, 9.0 * s, 2.0 * s);
        }
        NoticeIcon::Timer => {
            let cy = cy + 1.0 * s;
            if let Some(circle) = PathBuilder::from_circle(cx, cy, 8.0 * s) {
                stroke_path(pixmap, paint, &circle, line);
            }
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy);
            pb.line_to(cx, cy - 4.5 * s);
            pb.move_to(cx - 2.5 * s, cy - 11.0 * s);
            pb.line_to(cx + 2.5 * s, cy - 11.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Water => {
            // Gota: punta arriba y base redonda.
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 9.5 * s);
            pb.cubic_to(
                cx + 2.0 * s,
                cy - 5.5 * s,
                cx + 7.0 * s,
                cy - 1.5 * s,
                cx + 7.0 * s,
                cy + 3.0 * s,
            );
            pb.cubic_to(
                cx + 7.0 * s,
                cy + 7.0 * s,
                cx + 3.9 * s,
                cy + 9.5 * s,
                cx,
                cy + 9.5 * s,
            );
            pb.cubic_to(
                cx - 3.9 * s,
                cy + 9.5 * s,
                cx - 7.0 * s,
                cy + 7.0 * s,
                cx - 7.0 * s,
                cy + 3.0 * s,
            );
            pb.cubic_to(
                cx - 7.0 * s,
                cy - 1.5 * s,
                cx - 2.0 * s,
                cy - 5.5 * s,
                cx,
                cy - 9.5 * s,
            );
            pb.close();
            stroke(pixmap, paint, pb, line);
            // Brillo en la base.
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 3.6 * s, cy + 3.4 * s);
            pb.quad_to(cx - 3.4 * s, cy + 6.0 * s, cx - 0.8 * s, cy + 6.4 * s);
            stroke(pixmap, paint, pb, 1.4 * s);
        }
        NoticeIcon::Keyboard => {
            if let Some(body) =
                rounded_rect_path(cx - 10.0 * s, cy - 7.0 * s, 20.0 * s, 14.0 * s, 3.0 * s)
            {
                stroke_path(pixmap, paint, &body, 1.6 * s);
            }
            for row in [-3.0, 0.5] {
                for col in [-6.0, -2.0, 2.0, 6.0] {
                    fill_circle(pixmap, paint, cx + col * s, cy + row * s, 1.1 * s);
                }
            }
            fill_rounded_rect(
                pixmap,
                paint,
                cx - 5.0 * s,
                cy + 3.3 * s,
                10.0 * s,
                1.6 * s,
                0.8 * s,
            );
        }
        NoticeIcon::Installing => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 8.0 * s);
            pb.line_to(cx, cy + 3.0 * s);
            pb.move_to(cx - 4.5 * s, cy - 1.5 * s);
            pb.line_to(cx, cy + 3.0 * s);
            pb.line_to(cx + 4.5 * s, cy - 1.5 * s);
            pb.move_to(cx - 8.0 * s, cy + 8.0 * s);
            pb.line_to(cx + 8.0 * s, cy + 8.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::File => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx + 2.0 * s, cy - 9.0 * s);
            pb.line_to(cx - 6.0 * s, cy - 9.0 * s);
            pb.line_to(cx - 6.0 * s, cy + 9.0 * s);
            pb.line_to(cx + 7.0 * s, cy + 9.0 * s);
            pb.line_to(cx + 7.0 * s, cy - 4.0 * s);
            pb.close();
            pb.move_to(cx + 2.0 * s, cy - 9.0 * s);
            pb.line_to(cx + 2.0 * s, cy - 4.0 * s);
            pb.line_to(cx + 7.0 * s, cy - 4.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Clipboard => {
            if let Some(board) =
                rounded_rect_path(cx - 7.0 * s, cy - 7.5 * s, 14.0 * s, 17.0 * s, 2.5 * s)
            {
                stroke_path(pixmap, paint, &board, line);
            }
            fill_rounded_rect(
                pixmap,
                paint,
                cx - 3.5 * s,
                cy - 10.0 * s,
                7.0 * s,
                4.5 * s,
                1.2 * s,
            );
        }
        NoticeIcon::Inbox => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 9.0 * s, cy + 1.0 * s);
            pb.line_to(cx - 6.0 * s, cy - 7.0 * s);
            pb.line_to(cx + 6.0 * s, cy - 7.0 * s);
            pb.line_to(cx + 9.0 * s, cy + 1.0 * s);
            pb.line_to(cx + 9.0 * s, cy + 7.0 * s);
            pb.line_to(cx - 9.0 * s, cy + 7.0 * s);
            pb.close();
            pb.move_to(cx - 9.0 * s, cy + 1.0 * s);
            pb.line_to(cx - 4.0 * s, cy + 1.0 * s);
            pb.line_to(cx - 2.5 * s, cy + 3.5 * s);
            pb.line_to(cx + 2.5 * s, cy + 3.5 * s);
            pb.line_to(cx + 4.0 * s, cy + 1.0 * s);
            pb.line_to(cx + 9.0 * s, cy + 1.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Pin => {
            // Cabeza de la chincheta y su punta, inclinadas.
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 1.0 * s, cy - 9.0 * s);
            pb.line_to(cx + 9.0 * s, cy + 1.0 * s);
            pb.move_to(cx + 1.5 * s, cy - 6.5 * s);
            pb.line_to(cx - 4.5 * s, cy - 1.5 * s);
            pb.line_to(cx + 1.5 * s, cy + 4.5 * s);
            pb.line_to(cx + 6.5 * s, cy - 1.5 * s);
            pb.move_to(cx - 1.5 * s, cy + 1.5 * s);
            pb.line_to(cx - 8.5 * s, cy + 8.5 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Center => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 9.0 * s);
            pb.line_to(cx, cy + 9.0 * s);
            pb.move_to(cx - 10.0 * s, cy);
            pb.line_to(cx - 3.5 * s, cy);
            pb.move_to(cx - 6.5 * s, cy - 3.0 * s);
            pb.line_to(cx - 3.5 * s, cy);
            pb.line_to(cx - 6.5 * s, cy + 3.0 * s);
            pb.move_to(cx + 10.0 * s, cy);
            pb.line_to(cx + 3.5 * s, cy);
            pb.move_to(cx + 6.5 * s, cy - 3.0 * s);
            pb.line_to(cx + 3.5 * s, cy);
            pb.line_to(cx + 6.5 * s, cy + 3.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Monitor => {
            if let Some(screen) =
                rounded_rect_path(cx - 10.0 * s, cy - 8.0 * s, 20.0 * s, 13.0 * s, 2.0 * s)
            {
                stroke_path(pixmap, paint, &screen, line);
            }
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy + 5.0 * s);
            pb.line_to(cx, cy + 8.5 * s);
            pb.move_to(cx - 5.0 * s, cy + 9.0 * s);
            pb.line_to(cx + 5.0 * s, cy + 9.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Laptop => {
            if let Some(screen) =
                rounded_rect_path(cx - 8.0 * s, cy - 7.0 * s, 16.0 * s, 11.0 * s, 1.8 * s)
            {
                stroke_path(pixmap, paint, &screen, line);
            }
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 10.5 * s, cy + 7.5 * s);
            pb.line_to(cx + 10.5 * s, cy + 7.5 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Download => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 9.0 * s);
            pb.line_to(cx, cy + 3.0 * s);
            pb.move_to(cx - 4.5 * s, cy - 1.5 * s);
            pb.line_to(cx, cy + 3.0 * s);
            pb.line_to(cx + 4.5 * s, cy - 1.5 * s);
            pb.move_to(cx - 9.0 * s, cy + 3.0 * s);
            pb.line_to(cx - 9.0 * s, cy + 8.0 * s);
            pb.line_to(cx + 9.0 * s, cy + 8.0 * s);
            pb.line_to(cx + 9.0 * s, cy + 3.0 * s);
            stroke(pixmap, paint, pb, line);
        }
        NoticeIcon::Done => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx - 7.0 * s, cy);
            pb.line_to(cx - 2.0 * s, cy + 5.0 * s);
            pb.line_to(cx + 8.0 * s, cy - 6.0 * s);
            stroke(pixmap, paint, pb, 2.2 * s);
        }
        NoticeIcon::Failed => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 8.0 * s);
            pb.line_to(cx, cy + 2.5 * s);
            stroke(pixmap, paint, pb, 2.2 * s);
            fill_circle(pixmap, paint, cx, cy + 7.0 * s, 1.5 * s);
        }
    }
}

/// Traza las líneas de `pb` con puntas redondeadas.
pub(crate) fn stroke(pixmap: &mut Pixmap, paint: &Paint, pb: PathBuilder, width: f32) {
    if let Some(path) = pb.finish() {
        stroke_path(pixmap, paint, &path, width);
    }
}

/// Dibuja un trazado ya construido con el mismo estilo de puntas redondeadas.
pub(crate) fn stroke_path(pixmap: &mut Pixmap, paint: &Paint, path: &Path, width: f32) {
    let stroke = tiny_skia::Stroke {
        width,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        ..Default::default()
    };
    pixmap.stroke_path(path, paint, &stroke, Transform::identity(), None);
}

/// Insignia con el ícono de la app, montada sobre la esquina inferior derecha de la carátula
/// (`(x, y)` = esa esquina). Un marco negro la separa de la imagen.
fn draw_app_badge(pixmap: &mut Pixmap, icon: &Pixmap, x: f32, y: f32, s: f32, alpha: f32) {
    let (frame, inner) = (18.0 * s, 14.0 * s);
    let (fx, fy) = (x - frame + 4.0 * s, y - frame + 4.0 * s);
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color_rgba8(0, 0, 0, (alpha * 255.0) as u8);
    fill_rounded_rect(pixmap, &paint, fx, fy, frame, frame, 5.0 * s);
    let pad = (frame - inner) / 2.0;
    draw_cover(
        pixmap,
        Some(icon),
        fx + pad,
        fy + pad,
        inner,
        3.5 * s,
        alpha,
    );
}

/// Puntos bajo la carátula: uno por app con música; el de la mostrada, blanco.
fn draw_session_dots(pixmap: &mut Pixmap, g: &Geometry, index: usize, count: usize) {
    let s = g.scale;
    let (cover_x, cover_y, size) = g.cover_rect();
    let (r, gap) = (1.5 * s, 6.0 * s);
    let cy = cover_y + size + 5.0 * s;
    let first = cover_x + size / 2.0 - gap * (count - 1) as f32 / 2.0;
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    for i in 0..count {
        let a = if i == index { 255.0 } else { 90.0 };
        paint.set_color_rgba8(255, 255, 255, (g.alpha * g.player.extras * a) as u8);
        fill_circle(pixmap, &paint, first + gap * i as f32, cy, r);
    }
}

/// Barra inferior: pista gris y nivel `fraction` en blanco.
/// `thick` la engrosa cuando el mouse está encima.
fn draw_progress(
    pixmap: &mut Pixmap,
    g: &Geometry,
    thick: bool,
    fraction: f32,
    color: crate::settings::IslandColor,
) {
    let (bar_x, bar_cy, bar_w) = g.progress_bar();
    let h = if thick {
        g.player.thick.1
    } else {
        g.player.thick.0
    } * g.scale;
    let y = bar_cy - h / 2.0;
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let alpha = g.player.extras * g.fits(g.player.progress.1 + 4.0);
    paint.set_color_rgba8(255, 255, 255, (alpha * 48.0) as u8);
    fill_rounded_rect(pixmap, &paint, bar_x, y, bar_w, h, h / 2.0);

    let [r, g_color, b] = color.light();
    paint.set_color_rgba8(r, g_color, b, (alpha * 255.0) as u8);
    let filled = (bar_w * fraction.clamp(0.0, 1.0)).max(h);
    fill_rounded_rect(pixmap, &paint, bar_x, y, filled, h, h / 2.0);
}

/// Barra de volumen con un parlante a cada lado: apagado a la izquierda, sonando a la derecha.
fn draw_volume_bar(
    pixmap: &mut Pixmap,
    g: &Geometry,
    (x, cy, w): (f32, f32, f32),
    level: f32,
    color: crate::settings::IslandColor,
) {
    let s = g.scale;
    let alpha = g.player.extras * g.fits(cy + 8.0);
    let (x, y, w) = (g.x0 + x * s, g.y0 + cy * s, w * s);
    let h = 4.0 * s;
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color_rgba8(255, 255, 255, (alpha * 48.0) as u8);
    fill_rounded_rect(pixmap, &paint, x, y - h / 2.0, w, h, h / 2.0);
    let [r, green, b] = color.light();
    paint.set_color_rgba8(r, green, b, (alpha * 255.0) as u8);
    let filled = w * level.clamp(0.0, 1.0);
    if filled > 0.0 {
        fill_rounded_rect(pixmap, &paint, x, y - h / 2.0, filled.max(h), h, h / 2.0);
    }
    paint.set_color_rgba8(255, 255, 255, (alpha * 150.0) as u8);
    draw_volume_icon(pixmap, &paint, x - 15.0 * s, y, s, false);
    draw_volume_icon(pixmap, &paint, x + w + 12.0 * s, y, s, true);
}

/// Parlante de unos 7 px lógicos de alto, con ondas si `waves`.
fn draw_volume_icon(pixmap: &mut Pixmap, paint: &Paint, cx: f32, cy: f32, s: f32, waves: bool) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx - 4.0 * s, cy - 1.5 * s);
    pb.line_to(cx - 2.0 * s, cy - 1.5 * s);
    pb.line_to(cx + 1.0 * s, cy - 4.0 * s);
    pb.line_to(cx + 1.0 * s, cy + 4.0 * s);
    pb.line_to(cx - 2.0 * s, cy + 1.5 * s);
    pb.line_to(cx - 4.0 * s, cy + 1.5 * s);
    pb.close();
    if let Some(path) = pb.finish() {
        pixmap.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
    if waves {
        let mut pb = PathBuilder::new();
        for (x, reach) in [(3.0, 2.0), (5.2, 3.6)] {
            pb.move_to(cx + x * s, cy - reach * s);
            pb.quad_to(cx + (x + reach * 0.6) * s, cy, cx + x * s, cy + reach * s);
        }
        stroke(pixmap, paint, pb, 1.1 * s);
    }
}

/// Carátula con esquinas redondeadas; sin imagen, un marcador gris.
pub(crate) fn draw_cover(
    pixmap: &mut Pixmap,
    cover: Option<&Pixmap>,
    x: f32,
    y: f32,
    size: f32,
    radius: f32,
    alpha: f32,
) {
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    match cover {
        Some(img) => {
            let k = size / img.width() as f32;
            paint.shader = Pattern::new(
                img.as_ref(),
                SpreadMode::Pad,
                FilterQuality::Bicubic,
                alpha,
                Transform::from_scale(k, k).post_translate(x, y),
            );
        }
        None => paint.set_color_rgba8(48, 48, 52, (alpha * 255.0) as u8),
    }
    fill_rounded_rect(pixmap, &paint, x, y, size, size, radius);
}

/// Velocidades (rad/s) de las dos ondas que mueven cada barra; distintas para que no vayan al compás.
const BAR_SPEEDS: [(f32, f32); 4] = [(7.1, 3.3), (9.3, 4.7), (6.2, 5.9), (8.4, 2.8)];

/// Barras de audio junto al título en el reproductor. En pausa quedan quietas y bajas.
fn draw_bars(pixmap: &mut Pixmap, left: f32, cy: f32, s: f32, c: &Controls, t: f32, alpha: f32) {
    let (bar_w, gap) = (3.0 * s, 2.5 * s);
    let (min_h, max_h) = (3.0 * s, 16.0 * s);

    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    let [r, gr, b] = c.accent;
    paint.set_color_rgba8(r, gr, b, (alpha * 255.0) as u8);

    for (i, &(w1, w2)) in BAR_SPEEDS.iter().enumerate() {
        let level = if let (true, Some(levels)) = (c.playing, c.levels) {
            levels[i].clamp(0.0, 1.0)
        } else if c.playing {
            let k = i as f32;
            (0.5 + 0.3 * (t * w1 + k).sin() + 0.2 * (t * w2 + 2.0 * k).sin()).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let h = min_h + (max_h - min_h) * level;
        let x = left + i as f32 * (bar_w + gap);
        fill_rounded_rect(pixmap, &paint, x, cy - h / 2.0, bar_w, h, bar_w / 2.0);
    }
}

/// Íconos blancos del reproductor; el botón de letra indica si está activa.
/// El círculo tenue de fondo resalta el botón bajo el mouse.
#[allow(clippy::too_many_arguments)]
fn draw_button(
    pixmap: &mut Pixmap,
    button: Button,
    c: &Controls,
    cx: f32,
    cy: f32,
    s: f32,
    alpha: f32,
    color: crate::settings::IslandColor,
) {
    let a = (alpha * 255.0) as u8;
    let hovered = c.hovered == Some(button);
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };

    let bubble = style() == IslandStyle::Bubble || style().tinted();
    if button == Button::PlayPause && bubble {
        // En la burbuja y las tarjetas teñidas ningún botón lleva círculo: el de reproducir es
        // más grande.
        if hovered {
            paint.set_color_rgba8(255, 255, 255, (alpha * 30.0) as u8);
            fill_circle(pixmap, &paint, cx, cy, player(Shape::default()).play_r * s);
        }
    } else if button == Button::PlayPause {
        // El único botón relleno: lo principal se ve primero.
        paint.set_color_rgba8(
            242,
            242,
            244,
            (alpha * if hovered { 255.0 } else { 235.0 }) as u8,
        );
        fill_circle(pixmap, &paint, cx, cy, PLAY_RADIUS * s);
    } else if hovered {
        let radius = match button {
            Button::Shuffle | Button::Repeat => MODE_RADIUS,
            _ => BUTTON_RADIUS,
        };
        paint.set_color_rgba8(255, 255, 255, (alpha * 35.0) as u8);
        fill_circle(pixmap, &paint, cx, cy, radius * s);
    }

    // Los íconos, algo más chicos que su círculo: acompañan a la isla baja. En la burbuja,
    // anterior y siguiente son más grandes, sin círculo.
    let big = bubble && matches!(button, Button::Prev | Button::Next);
    let s = s * ICON_SCALE * if big { 1.35 } else { 1.0 };
    let [r, g, b] = color.light();
    match button {
        Button::Lyrics => {
            let bubble_a = if c.lyrics_active {
                a
            } else {
                (alpha * 125.0) as u8
            };
            paint.set_color_rgba8(r, g, b, bubble_a);

            let bw = 16.0 * s;
            let bh = 11.5 * s;
            let bx = cx - bw / 2.0;
            let by = cy - bh / 2.0 - 1.0 * s;

            if c.lyrics_active {
                fill_rounded_rect(pixmap, &paint, bx, by, bw, bh, 3.5 * s);
                let mut pb = PathBuilder::new();
                pb.move_to(bx + 2.5 * s, by + bh - 1.0 * s);
                pb.line_to(bx - 1.0 * s, by + bh + 3.2 * s);
                pb.line_to(bx + 6.0 * s, by + bh - 1.0 * s);
                pb.close();
                if let Some(path) = pb.finish() {
                    pixmap.fill_path(
                        &path,
                        &paint,
                        FillRule::Winding,
                        Transform::identity(),
                        None,
                    );
                }
                paint.set_color_rgba8(0, 0, 0, a);
                fill_rounded_rect(
                    pixmap,
                    &paint,
                    cx - 3.8 * s,
                    cy - 3.2 * s,
                    2.0 * s,
                    3.2 * s,
                    0.8 * s,
                );
                fill_rounded_rect(
                    pixmap,
                    &paint,
                    cx + 1.6 * s,
                    cy - 3.2 * s,
                    2.0 * s,
                    3.2 * s,
                    0.8 * s,
                );
            } else {
                if let Some(body) = rounded_rect_path(bx, by, bw, bh, 3.5 * s) {
                    stroke_path(pixmap, &paint, &body, 1.4 * s);
                }
                let mut pb = PathBuilder::new();
                pb.move_to(bx + 2.5 * s, by + bh - 0.5 * s);
                pb.line_to(bx - 1.0 * s, by + bh + 3.2 * s);
                pb.line_to(bx + 6.0 * s, by + bh - 0.5 * s);
                stroke(pixmap, &paint, pb, 1.4 * s);
                fill_rounded_rect(
                    pixmap,
                    &paint,
                    cx - 3.8 * s,
                    cy - 3.2 * s,
                    1.8 * s,
                    2.8 * s,
                    0.6 * s,
                );
                fill_rounded_rect(
                    pixmap,
                    &paint,
                    cx + 1.6 * s,
                    cy - 3.2 * s,
                    1.8 * s,
                    2.8 * s,
                    0.6 * s,
                );
            }
        }
        Button::PlayPause => {
            // En la burbuja va blanco y más grande, sin círculo.
            let s = if bubble { s * 1.6 } else { s };
            if bubble {
                paint.set_color_rgba8(242, 242, 244, a);
            } else {
                paint.set_color_rgba8(17, 18, 20, a);
            }
            if c.playing {
                let bar_w = 3.6 * s;
                let bar_h = 13.0 * s;
                let r = 1.2 * s;
                fill_rounded_rect(
                    pixmap,
                    &paint,
                    cx - 4.8 * s,
                    cy - bar_h / 2.0,
                    bar_w,
                    bar_h,
                    r,
                );
                fill_rounded_rect(
                    pixmap,
                    &paint,
                    cx + 1.2 * s,
                    cy - bar_h / 2.0,
                    bar_w,
                    bar_h,
                    r,
                );
            } else {
                fill_triangle(pixmap, &paint, cx - 4.5 * s, cy, 11.5 * s, 13.0 * s);
            }
        }
        Button::Prev => {
            paint.set_color_rgba8(r, g, b, a);
            let tri_w = 6.0 * s;
            let tri_h = 10.0 * s;
            // La caja conjunta de los dos triángulos queda centrada en `cx`.
            fill_triangle(pixmap, &paint, cx - 0.25 * s, cy, -tri_w, tri_h);
            fill_triangle(pixmap, &paint, cx + 6.25 * s, cy, -tri_w, tri_h);
        }
        Button::Next => {
            paint.set_color_rgba8(r, g, b, a);
            let tri_w = 6.0 * s;
            let tri_h = 10.0 * s;
            fill_triangle(pixmap, &paint, cx - 6.25 * s, cy, tri_w, tri_h);
            fill_triangle(pixmap, &paint, cx + 0.25 * s, cy, tri_w, tri_h);
        }
        // Encendido, con el color pleno y un punto debajo; apagado, tenue.
        Button::Shuffle => {
            let active = c.shuffle == Some(true);
            paint.set_color_rgba8(r, g, b, mode_alpha(active, alpha));
            // Dos líneas que se cruzan y terminan en punta de flecha a la derecha.
            for dir in [1.0, -1.0] {
                let mut pb = PathBuilder::new();
                pb.move_to(cx - 7.5 * s, cy + dir * 3.6 * s);
                pb.line_to(cx - 4.2 * s, cy + dir * 3.6 * s);
                pb.line_to(cx + 2.2 * s, cy - dir * 3.6 * s);
                pb.line_to(cx + 7.0 * s, cy - dir * 3.6 * s);
                pb.move_to(cx + 4.8 * s, cy - dir * 3.6 * s - 2.2 * s);
                pb.line_to(cx + 7.0 * s, cy - dir * 3.6 * s);
                pb.line_to(cx + 4.8 * s, cy - dir * 3.6 * s + 2.2 * s);
                stroke(pixmap, &paint, pb, 1.5 * s);
            }
            if active {
                fill_circle(pixmap, &paint, cx, cy + 9.5 * s, 1.2 * s);
            }
        }
        Button::Repeat => {
            let repeat = c.repeat.unwrap_or(crate::media::Repeat::Off);
            let active = repeat != crate::media::Repeat::Off;
            paint.set_color_rgba8(r, g, b, mode_alpha(active, alpha));
            // Dos medias vueltas con punta de flecha: arriba hacia la derecha, abajo al revés.
            for dir in [1.0, -1.0] {
                let mut pb = PathBuilder::new();
                pb.move_to(cx - dir * 7.5 * s, cy - dir * 0.6 * s);
                pb.line_to(cx - dir * 7.5 * s, cy - dir * 1.4 * s);
                pb.quad_to(
                    cx - dir * 7.5 * s,
                    cy - dir * 4.2 * s,
                    cx - dir * 4.6 * s,
                    cy - dir * 4.2 * s,
                );
                pb.line_to(cx + dir * 6.2 * s, cy - dir * 4.2 * s);
                pb.move_to(cx + dir * 4.0 * s, cy - dir * 4.2 * s - 2.2 * s);
                pb.line_to(cx + dir * 6.2 * s, cy - dir * 4.2 * s);
                pb.line_to(cx + dir * 4.0 * s, cy - dir * 4.2 * s + 2.2 * s);
                stroke(pixmap, &paint, pb, 1.5 * s);
            }
            if repeat == crate::media::Repeat::Track {
                // Un 1 en el centro: se repite solo esta canción.
                let mut pb = PathBuilder::new();
                pb.move_to(cx - 1.1 * s, cy - 1.0 * s);
                pb.line_to(cx + 0.3 * s, cy - 2.0 * s);
                pb.line_to(cx + 0.3 * s, cy + 2.0 * s);
                stroke(pixmap, &paint, pb, 1.3 * s);
            }
            if active {
                fill_circle(pixmap, &paint, cx, cy + 9.5 * s, 1.2 * s);
            }
        }
    }
}

/// Opacidad de los botones de aleatorio y repetir: plena si están encendidos.
fn mode_alpha(active: bool, alpha: f32) -> u8 {
    (alpha * if active { 255.0 } else { 115.0 }) as u8
}

pub(crate) fn fill_circle(pixmap: &mut Pixmap, paint: &Paint, cx: f32, cy: f32, r: f32) {
    if let Some(circle) = PathBuilder::from_circle(cx, cy, r) {
        pixmap.fill_path(
            &circle,
            paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// Triángulo con la base vertical en `x` (alto `h`, centrado en `cy`) y la punta en `x + w`.
/// Con `w` negativo apunta a la izquierda.
fn fill_triangle(pixmap: &mut Pixmap, paint: &Paint, x: f32, cy: f32, w: f32, h: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(x, cy - h / 2.0);
    pb.line_to(x + w, cy);
    pb.line_to(x, cy + h / 2.0);
    pb.close();
    if let Some(path) = pb.finish() {
        pixmap.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// Constante para aproximar un cuarto de círculo con una curva cúbica.
const KAPPA: f32 = 0.552_284_8;

/// Rellena un rectángulo con las cuatro esquinas redondeadas.
pub(crate) fn fill_rounded_rect(
    pixmap: &mut Pixmap,
    paint: &Paint,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        pixmap.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
    }
}

/// Ícono de la bandeja: una mini isla negra con borde gris, visible en barras claras y oscuras.
pub fn tray_icon(size: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(size, size)?;
    let s = size as f32;
    let line = (s / 16.0).max(1.0);
    let (h, y) = (s * 0.44, s * 0.28);
    let path = rounded_rect_path(line / 2.0, y, s - line, h, h / 2.0)?;
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    paint.set_color_rgba8(0, 0, 0, 255);
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    paint.set_color_rgba8(170, 170, 176, 255);
    let stroke = tiny_skia::Stroke {
        width: line,
        ..Default::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    Some(pixmap)
}

/// Rayo de la pila que se está cargando, separado del relleno por un borde oscuro.
fn draw_bolt(pixmap: &mut Pixmap, paint: &Paint, cx: f32, cy: f32, s: f32) {
    let mut pb = PathBuilder::new();
    pb.move_to(cx + 1.6 * s, cy - 8.5 * s);
    pb.line_to(cx - 4.4 * s, cy + 1.2 * s);
    pb.line_to(cx - 0.4 * s, cy + 1.2 * s);
    pb.line_to(cx - 1.6 * s, cy + 8.5 * s);
    pb.line_to(cx + 4.4 * s, cy - 1.2 * s);
    pb.line_to(cx + 0.4 * s, cy - 1.2 * s);
    pb.close();
    let Some(path) = pb.finish() else { return };
    let mut outline = Paint {
        anti_alias: true,
        ..Default::default()
    };
    outline.set_color_rgba8(0, 0, 0, 190);
    stroke_path(pixmap, &outline, &path, 3.0 * s);
    pixmap.fill_path(&path, paint, FillRule::Winding, Transform::identity(), None);
}

/// Construye el contorno redondeado para reutilizarlo como relleno, borde o recorte.
pub(crate) fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = r * KAPPA;
    let (x1, y1) = (x + w, y + h);
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x1 - r, y);
    pb.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    pb.line_to(x1, y1 - r);
    pb.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    pb.line_to(x + r, y1);
    pb.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_letra_alarga_la_isla_sin_ensancharla() {
        let lyrics = Shape {
            lyrics: 1.0,
            ..Shape::default()
        };
        assert_eq!(expanded_size(Shape::default()).0, expanded_size(lyrics).0);
        assert!(expanded_size(lyrics).1 > expanded_size(Shape::default()).1);
        let scale = 1.5;
        let (w, h) = window_size();
        let (w, h) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
        let mut image = Pixmap::new(w, h).unwrap();
        let areas = draw(
            &mut image,
            scale,
            1.0,
            1.0,
            lyrics,
            None,
            Indicators::default(),
            None,
            None,
            None,
            0.0,
            None,
            Some(LyricsInfo {
                lines: vec![(0, "Verso".into())],
                shift: 0.0,
                sung: None,
                status: None,
            }),
            false,
            crate::settings::IslandColor::default(),
            crate::workspace::Page::Music,
        )
        .unwrap();
        let g = geometry(w as f32, h as f32, scale, 1.0, 1.0, lyrics);
        let area = areas.lyrics.unwrap();
        // Debajo de los controles, dentro de la isla y centrada en ella.
        assert!(area.cy - area.half_height >= g.y0 + (BUTTONS_Y + PLAY_RADIUS) * scale);
        assert!(area.cy + area.half_height <= g.y0 + g.h);
        assert!(area.x >= g.x0 + EDGE * scale && area.x + area.w <= g.x1() - EDGE * scale);
        assert!(((area.x - g.x0) - (g.x1() - area.x - area.w)).abs() < 0.5);
    }

    /// La pila se llena con la carga, y sin lectura no parece vacía.
    #[test]
    fn la_pila_muestra_la_carga_real() {
        let ink = |percent, charging| {
            let mut image = Pixmap::new(48, 48).unwrap();
            let mut paint = Paint::default();
            paint.set_color_rgba8(255, 255, 255, 255);
            let icon = NoticeIcon::Battery(Charge { percent, charging });
            draw_notice_icon(&mut image, &paint, icon, 24.0, 24.0, 1.6);
            image
                .pixels()
                .iter()
                .map(|p| u32::from(p.alpha()))
                .sum::<u32>()
        };
        let levels: Vec<_> = [0, 20, 50, 80, 100]
            .into_iter()
            .map(|percent| ink(Some(percent), false))
            .collect();
        assert!(
            levels.windows(2).all(|pair| pair[0] < pair[1]),
            "{levels:?}"
        );
        assert_ne!(ink(None, false), ink(Some(0), false));
        assert_ne!(ink(Some(50), true), ink(Some(50), false));
        let color = |percent, charging| Charge { percent, charging }.color();
        assert_eq!(color(Some(15), false), BATTERY_COLOR);
        assert_eq!(color(Some(15), true), BATTERY_CHARGING_COLOR);
        assert_eq!(color(Some(80), false), BATTERY_NORMAL_COLOR);
        assert_eq!(color(None, false), BATTERY_NORMAL_COLOR);
    }

    #[test]
    fn iconos_de_dispositivo_son_distintos_y_caben_a_distintas_escalas() {
        use crate::battery::DeviceKind;
        let kinds = [
            DeviceKind::Mouse,
            DeviceKind::Keyboard,
            DeviceKind::Headphones,
            DeviceKind::Speaker,
            DeviceKind::Gamepad,
            DeviceKind::Unknown,
        ];
        for scale in [1.0, 1.25, 2.0] {
            let size = (32.0_f32 * scale).ceil() as u32;
            let mut drawings = std::collections::HashSet::new();
            let mut paint = Paint::default();
            paint.set_color_rgba8(255, 255, 255, 255);
            for kind in kinds {
                let mut image = Pixmap::new(size, size).unwrap();
                draw_notice_icon(
                    &mut image,
                    &paint,
                    device_icon(kind),
                    size as f32 / 2.0,
                    size as f32 / 2.0,
                    scale,
                );
                assert!(image.pixels().iter().any(|p| p.alpha() != 0));
                for x in 0..size {
                    assert_eq!(image.pixel(x, 0).unwrap().alpha(), 0);
                    assert_eq!(image.pixel(x, size - 1).unwrap().alpha(), 0);
                }
                for y in 0..size {
                    assert_eq!(image.pixel(0, y).unwrap().alpha(), 0);
                    assert_eq!(image.pixel(size - 1, y).unwrap().alpha(), 0);
                }
                assert!(
                    drawings.insert(image.data().to_vec()),
                    "dos tipos comparten el mismo dibujo"
                );
            }
        }
    }
    use std::time::Instant;

    fn controls() -> Controls {
        Controls {
            playing: true,
            hovered: None,
            seek_hover: None,
            accent: [200, 120, 60],
            tones: None,
            volume: 0.7,
            progress: Some(0.4),
            sessions: (0, 1),
            cover_hovered: false,
            pressed: None,
            levels: Some([0.6, 0.4, 0.3, 0.2]),
            lyrics_active: false,
            lyrics_available: false,
            shuffle: None,
            repeat: None,
        }
    }

    #[test]
    fn barras_reales_ocupan_su_espacio_en_el_reproductor() {
        for scale in [1.0, 1.25, 2.0] {
            let (w, h) = window_size();
            let (w, h) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
            for lyrics in [0.0, 1.0] {
                for (page, p, playing, changes) in [
                    (crate::workspace::Page::Music, 1.0, true, true),
                    (crate::workspace::Page::Music, 1.0, false, false),
                    (crate::workspace::Page::Music, 0.0, true, false),
                    (crate::workspace::Page::Share, 1.0, true, false),
                ] {
                    let render = |level| {
                        let mut image = Pixmap::new(w, h).unwrap();
                        let mut c = controls();
                        c.playing = playing;
                        c.levels = Some([level; 4]);
                        let areas = draw(
                            &mut image,
                            scale,
                            p,
                            1.0,
                            Shape {
                                lyrics,
                                ..Shape::default()
                            },
                            Some(c),
                            Indicators::default(),
                            None,
                            None,
                            None,
                            0.0,
                            None,
                            None,
                            false,
                            crate::settings::IslandColor::default(),
                            page,
                        );
                        (image, areas)
                    };
                    let (quiet, _) = render(0.0);
                    let (loud, areas) = render(1.0);
                    let mut changed = false;
                    for (i, (a, b)) in quiet.pixels().iter().zip(loud.pixels()).enumerate() {
                        if a == b {
                            continue;
                        }
                        changed = true;
                        let x = (i as u32 % w) as f32;
                        let y = (i as u32 / w) as f32;
                        let text = &areas.as_ref().unwrap().text;
                        let g = geometry(
                            w as f32,
                            h as f32,
                            scale,
                            p,
                            1.0,
                            Shape {
                                lyrics,
                                ..Shape::default()
                            },
                        );
                        assert!(x > text.x + text.w, "las barras invaden el título");
                        assert!(
                            x >= g.x0 + BARS_X * scale - 1.0,
                            "las barras invaden el tiempo restante"
                        );
                        assert!(x < g.x0 + (EXPANDED_COMPACT.0 - COVER_PAD_X) * scale);
                        assert!(
                            y >= g.y0 + COVER_PAD_TOP * scale - 1.0
                                && y < g.y0 + (PROGRESS_Y - PROGRESS_HIT) * scale,
                            "las barras invaden la barra de progreso"
                        );
                    }
                    assert_eq!(changed, changes);
                }
            }
        }
    }

    /// En Portada, con la carátula grande y con la letra, cada control responde en su lugar, no
    /// pisa a otro y lo que no se ve tampoco recibe clics.
    #[test]
    fn portada_responde_solo_a_lo_que_muestra() {
        set_style(IslandStyle::Cover);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (w, h) = window_size();
            let (w, h) = ((w * scale).ceil(), (h * scale).ceil());
            for lyrics in [0.0, 1.0] {
                let shape = Shape {
                    lyrics,
                    ..Shape::default()
                };
                let g = geometry(w, h, scale, 1.0, 1.0, shape);
                assert!(g.y0 + g.h <= h, "no cabe en la ventana");
                let hit = |x, y| {
                    hit_test(
                        w,
                        h,
                        scale,
                        1.0,
                        1.0,
                        shape,
                        true,
                        true,
                        false,
                        true,
                        (true, true),
                        x,
                        y,
                    )
                };
                let buttons: Vec<_> = button_centers(&g, scale, true, (true, true)).collect();
                assert_eq!(buttons.len(), if lyrics == 0.0 { 6 } else { 4 });
                for &(button, x, y) in &buttons {
                    assert_eq!(hit(x, y), Some(Hit::Button(button)));
                    assert!(x - BUTTON_RADIUS * scale >= g.x0, "{button:?}");
                    assert!(x + BUTTON_RADIUS * scale <= g.x1(), "{button:?}");
                    assert!(y + BUTTON_RADIUS * scale <= g.y0 + g.h);
                }
                for (i, a) in buttons.iter().enumerate() {
                    for b in &buttons[i + 1..] {
                        let apart = (a.1 - b.1).hypot(a.2 - b.2);
                        assert!(apart >= 2.0 * BUTTON_RADIUS * scale, "{:?} {:?}", a.0, b.0);
                    }
                }
                let mut found = (false, false);
                for y in 0..h as u32 {
                    match hit(g.x0 + g.w / 2.0, y as f32) {
                        Some(Hit::Seek(_)) => found.0 = true,
                        Some(Hit::Volume(_)) => found.1 = true,
                        _ => {}
                    }
                }
                let shown = lyrics == 0.0;
                assert_eq!(found, (shown, shown));
                // La salida de audio queda dentro de la tarjeta y libre de los demás.
                let ([x, y, bw, bh], alpha) = tinted_output(lyrics);
                assert_eq!(alpha, 1.0);
                assert!((x + bw) * scale <= g.w && (y + bh) * scale <= g.h);
                let (ox, oy) = (g.x0 + (x + bw / 2.0) * scale, g.y0 + (y + bh / 2.0) * scale);
                for side in [-0.5, 0.0, 0.5] {
                    assert_eq!(hit(ox + side * bw * scale, oy), None);
                }
                for (battery, update) in [(true, true), (true, false), (false, true)] {
                    let (ix, iy) = indicator_center(&g, 1.0, battery, update, shape);
                    assert_eq!(hit(ix, iy), None);
                    let free = (ix - ox).abs() >= (bw / 2.0 + INDICATOR_HIT_R) * scale
                        || (iy - oy).abs() >= (bh / 2.0 + INDICATOR_HIT_R) * scale;
                    assert!(free, "un indicador pisa la salida de audio");
                }
                let update = indicator_center(&g, 1.0, false, true, shape).0;
                let battery = indicator_center(&g, 1.0, true, true, shape).0;
                assert!((update - battery).abs() >= 2.0 * INDICATOR_HIT_R * scale);
            }
        }
    }

    /// Al transformarse, la carátula nunca se sale de la tarjeta ni el título se ve a mitad de
    /// camino, cuando todavía lo taparía.
    #[test]
    fn portada_se_transforma_en_letra_sin_encimar() {
        set_style(IslandStyle::Cover);
        for step in 0..=20 {
            let t = step as f32 / 20.0;
            let shape = Shape {
                lyrics: t,
                ..Shape::default()
            };
            let player = player(shape);
            let (_, height) = expanded_size(shape);
            let (x, y, side, _) = player.cover;
            assert!(x + side < player.w && y + side < height, "{t}");
            assert!(player.buttons_cy + BUTTON_RADIUS < height, "{t}");
            assert!((0.0..=1.0).contains(&player.text_alpha));
            if (0.25..=0.8).contains(&t) {
                assert!(player.text_alpha < 0.01 && player.extras < 0.01, "{t}");
            }
        }
        // El rebote del resorte no saca nada de lugar.
        let past = Shape {
            lyrics: 1.1,
            ..Shape::default()
        };
        assert_eq!(player(past).cover, COVER_LYRICS_PLAYER.cover);
    }

    /// Las otras páginas y la música vacía no caben en la tarjeta angosta: usan la de siempre.
    #[test]
    fn portada_solo_cambia_el_reproductor() {
        set_style(IslandStyle::Cover);
        assert!(open_width(Shape::default()) < ISLAND_W);
        for shape in [
            Shape {
                share: true,
                ..Shape::default()
            },
            Shape {
                timer: true,
                ..Shape::default()
            },
            Shape {
                empty_music: true,
                ..Shape::default()
            },
        ] {
            assert_eq!(open_width(shape), ISLAND_W);
            assert_eq!(expanded_size(shape).0, ISLAND_W);
        }
    }

    #[test]
    fn aleatorio_y_repetir_solo_aparecen_si_la_app_los_ofrece() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (w, h) = window_size();
            let (w, h) = ((w * scale).ceil(), (h * scale).ceil());
            let g = geometry(w, h, scale, 1.0, 1.0, Shape::default());
            let hit = |modes, x, y| {
                hit_test(
                    w,
                    h,
                    scale,
                    1.0,
                    1.0,
                    Shape::default(),
                    false,
                    false,
                    false,
                    true,
                    modes,
                    x,
                    y,
                )
            };
            let all: Vec<_> = button_centers(&g, scale, true, (true, true)).collect();
            assert_eq!(all.len(), 6);
            // Cada botón responde en su centro: las zonas de clic no se pisan.
            for &(button, x, y) in &all {
                assert!(hit((true, true), x, y) == Some(Hit::Button(button)));
            }
            for (i, &(_, ax, _)) in all.iter().enumerate() {
                for &(_, bx, _) in &all[i + 1..] {
                    assert!((ax - bx).abs() >= (MODE_RADIUS + BUTTON_RADIUS) * scale);
                }
            }
            for &(button, x, y) in &all {
                let expected = !matches!(button, Button::Shuffle | Button::Repeat);
                assert_eq!(hit((false, false), x, y).is_some(), expected);
            }
        }
    }

    #[test]
    fn letra_solo_se_dibuja_y_recibe_clics_cuando_esta_disponible() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (w, h) = window_size();
            let (w, h) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
            let g = geometry(w as f32, h as f32, scale, 1.0, 1.0, Shape::default());
            let (_, lx, ly) = button_centers(&g, scale, true, (false, false))
                .find(|&(button, _, _)| button == Button::Lyrics)
                .unwrap();
            for available in [false, true] {
                let buttons: Vec<_> =
                    button_centers(&g, scale, available, (false, false)).collect();
                assert_eq!(buttons.len(), if available { 4 } else { 3 });
                let mut image = Pixmap::new(w, h).unwrap();
                let mut c = controls();
                c.lyrics_available = available;
                for (button, x, y) in buttons {
                    draw_button(
                        &mut image,
                        button,
                        &c,
                        x,
                        y,
                        scale,
                        1.0,
                        crate::settings::IslandColor::default(),
                    );
                    assert!(
                        hit_test(
                            w as f32,
                            h as f32,
                            scale,
                            1.0,
                            1.0,
                            Shape::default(),
                            false,
                            false,
                            false,
                            available,
                            (false, false),
                            x,
                            y
                        ) == Some(Hit::Button(button))
                    );
                }
                assert_eq!(
                    image
                        .pixel((lx - 3.0 * scale) as u32, (ly - 2.0 * scale) as u32)
                        .unwrap()
                        .alpha()
                        > 0,
                    available
                );
                let hit = hit_test(
                    w as f32,
                    h as f32,
                    scale,
                    1.0,
                    1.0,
                    Shape::default(),
                    false,
                    false,
                    false,
                    available,
                    (false, false),
                    lx,
                    ly,
                );
                assert_eq!(hit == Some(Hit::Button(Button::Lyrics)), available);
            }
        }
    }

    /// Milisegundos promedio de un cuadro de `draw` en una ventana a escala 1,25.
    fn frame_ms(p: f32) -> f64 {
        let (w, h) = window_size();
        let mut pixmap = Pixmap::new((w * 1.25).ceil() as u32, (h * 1.25).ceil() as u32).unwrap();
        let runs = 200;
        let start = Instant::now();
        for i in 0..runs {
            draw(
                &mut pixmap,
                1.25,
                p,
                1.0,
                Shape::default(),
                Some(controls()),
                Indicators::default(),
                None,
                None,
                None,
                i as f32 / 30.0,
                None,
                None,
                false,
                crate::settings::IslandColor::default(),
                crate::workspace::Page::Music,
            );
        }
        start.elapsed().as_secs_f64() * 1000.0 / runs as f64
    }

    /// Cuánto cuesta dibujar la línea y el reproductor extendido con barras.
    /// Con margen de sobra para equipos lentos; sin optimizar (tests en debug), 20 veces más.
    #[test]
    fn dibujar_un_cuadro_es_barato() {
        let slack = if cfg!(debug_assertions) { 20.0 } else { 1.0 };
        let (collapsed, expanded) = (frame_ms(0.0), frame_ms(1.0));
        println!("contraida: {collapsed:.3} ms, expandida: {expanded:.3} ms");
        assert!(collapsed < 0.5 * slack, "contraida: {collapsed:.3} ms");
        assert!(expanded < 2.0 * slack, "expandida: {expanded:.3} ms");
    }

    #[test]
    fn indicadores_quedan_dentro_del_contorno_y_responden_sin_musica() {
        let indicators = Indicators {
            battery: true,
            battery_low: true,
            update: true,
            ..Indicators::default()
        };
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (w, h) = window_size();
            let (w, h) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
            for step in 0..=22 {
                let p = step as f32 * 0.05;
                let g = geometry(w as f32, h as f32, scale, p, 1.0, Shape::default());
                let mut image = Pixmap::new(w, h).unwrap();
                draw_indicators(&mut image, &g, p, indicators, Shape::default());
                for (index, pixel) in image.pixels().iter().enumerate() {
                    if pixel.alpha() == 0 {
                        continue;
                    }
                    let x = (index as u32 % w) as f32 + 0.5;
                    let y = (index as u32 / w) as f32 + 0.5;
                    let cx = x.clamp(g.x0 + g.r, g.x1() - g.r);
                    let cy = y.clamp(g.y0 + g.r, g.y0 + g.h - g.r);
                    assert!(
                        (x - cx).hypot(y - cy) <= g.r + 0.75,
                        "indicador fuera del contorno: escala={scale}, progreso={p}, ({x},{y})"
                    );
                }
                for (battery, hit) in [(true, Hit::Battery), (false, Hit::Update)] {
                    let (x, y) =
                        indicator_center(&g, p, battery, indicators.update, Shape::default());
                    assert!(
                        indicator_hit_test(
                            w as f32,
                            h as f32,
                            scale,
                            p,
                            1.0,
                            Shape::default(),
                            indicators,
                            x,
                            y
                        ) == if g.alpha >= 1.0 { Some(hit) } else { None }
                    );
                }
            }
        }
    }

    /// Sin nada sonando, ningún diseño deja la píldora: todos descansan en la línea.
    #[test]
    fn sin_musica_todos_los_disenos_descansan_en_la_linea() {
        for style in IslandStyle::ALL {
            assert_eq!(rest_style_of(style, true), IslandStyle::Card);
            assert_eq!(rest_style_of(style, false), style.resting());
        }
    }

    #[test]
    fn bateria_se_integra_dentro_del_extremo_de_la_franja() {
        let scale = 1.25;
        let (w, h) = window_size();
        let mut pixmap = Pixmap::new((w * scale).ceil() as u32, (h * scale).ceil() as u32).unwrap();
        let width = pixmap.width() as f32;
        let (left, top, right, bottom) = edge_strip_bounds(width, scale, true);
        draw_edge_battery_marker(&mut pixmap, scale);
        let mut visible = false;
        for (index, px) in pixmap.pixels().iter().enumerate() {
            if px.alpha() == 0 {
                continue;
            }
            visible = true;
            let x = (index as u32 % pixmap.width()) as f32;
            let y = (index as u32 / pixmap.width()) as f32;
            assert!(x >= left.floor() && x < right.ceil() && y >= top && y < bottom.ceil());
            assert!(x >= (width - edge_strip_width(scale)) / 2.0);
            assert!(px.red() > px.green() && px.green() > px.blue());
        }
        assert!(visible);
    }

    /// En cada paso de la animación, todo lo que se pinta cae dentro de `bounds`: si no, esa
    /// zona no se limpia en el cuadro siguiente y quedan restos de la isla expandida.
    #[test]
    fn lo_pintado_cabe_en_la_zona() {
        painted_within_bounds(IslandStyle::Card, 1);
    }

    #[test]
    fn lo_pintado_por_portada_cabe_en_la_zona() {
        painted_within_bounds(IslandStyle::Cover, 2);
    }

    /// `stride`: cada cuántos pasos de la animación se revisa uno.
    fn painted_within_bounds(style: IslandStyle, stride: usize) {
        set_style(style);
        let scale = 1.25;
        let (w, h) = window_size();
        let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
        let notice = Notice {
            icon: NoticeIcon::Audio,
            color: [255, 255, 255],
        };
        for shape in [
            Shape::default(),
            Shape {
                empty_music: true,
                ..Shape::default()
            },
            Shape {
                lyrics: 0.5,
                ..Shape::default()
            },
            Shape {
                lyrics: 1.0,
                ..Shape::default()
            },
            Shape {
                notice: 1.0,
                ..Shape::default()
            },
        ] {
            for step in (0..=22).step_by(stride) {
                let p = step as f32 * 0.05;
                for presence in [0.4, 1.0] {
                    let mut pixmap = Pixmap::new(pw, ph).unwrap();
                    let c = controls();
                    let notice = (shape.notice > 0.0).then_some((&notice, 1.0));
                    draw(
                        &mut pixmap,
                        scale,
                        p,
                        presence,
                        shape,
                        (!shape.empty_music).then_some(c),
                        Indicators {
                            battery: true,
                            battery_low: true,
                            update: true,
                            ..Indicators::default()
                        },
                        notice,
                        None,
                        None,
                        0.0,
                        None,
                        None,
                        false,
                        crate::settings::IslandColor::default(),
                        crate::workspace::Page::Music,
                    );
                    let (x0, y0, x1, y1) = bounds(pw as f32, ph as f32, scale, p, presence, shape);
                    for (i, px) in pixmap.pixels().iter().enumerate() {
                        let (x, y) = ((i as u32 % pw) as f32, (i as u32 / pw) as f32);
                        assert!(
                            px.alpha() == 0 || (x >= x0.floor() && x < x1.ceil() && y >= y0.floor() && y < y1.ceil()),
                            "p = {p}, presence = {presence}, shape = {shape:?}: píxel ({x}, {y}) fuera de {:?}",
                            (x0, y0, x1, y1)
                        );
                    }
                }
            }
        }
    }
}
