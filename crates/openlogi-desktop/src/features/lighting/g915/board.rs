//! Generic G915 X boards. Rectangles only: no brand mark, no legend icons.
//!
//! Key ids `1`–`111` are the USB HID usage minus 3. Both boards share them.
//! The full-size board adds provisional G-key ids `180`–`188`. Modifier ids
//! `221`–`228` are a preview-only range and are not sent to the keyboard.
//! Strip buttons are decoration and are not selectable.

/// Which board to draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoardKind {
    /// Tenkeyless, with the top media strip.
    Tkl,
    /// Full size, with the G column and the numeric pad.
    Full,
}

/// One shape on the board, in key units (a letter key is 1 by 1).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    /// Device key id, when this shape can be selected and painted.
    pub id: Option<u16>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Draw a circle instead of a rectangle.
    pub round: bool,
    pub label: &'static str,
}

/// Pixels per key unit. Effects, per-key, and the power card each have their own.
pub(crate) fn unit_px(kind: BoardKind, page: PageScale) -> f32 {
    match (page, kind) {
        (PageScale::Effects, BoardKind::Tkl) => 31.,
        (PageScale::Effects, BoardKind::Full) => 26.,
        (PageScale::PerKey, BoardKind::Tkl) => 34.,
        (PageScale::PerKey, BoardKind::Full) => 33.,
        (PageScale::Power, BoardKind::Tkl) => 8.,
        (PageScale::Power, BoardKind::Full) => 7.,
    }
}

/// Which page is measuring the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PageScale {
    Effects,
    PerKey,
    Power,
}

const TKL_WIDTH: f32 = 18.25;
const FULL_WIDTH: f32 = 23.75;
const HEIGHT: f32 = 7.25;

/// Board width in key units.
#[must_use]
pub(crate) fn width(kind: BoardKind) -> f32 {
    match kind {
        BoardKind::Tkl => TKL_WIDTH,
        BoardKind::Full => FULL_WIDTH,
    }
}

/// Board height in key units. Both boards include the top strip.
#[must_use]
pub(crate) const fn height() -> f32 {
    HEIGHT
}

/// Every shape, origin at the top left of the strip.
#[must_use]
pub(crate) fn shapes(kind: BoardKind) -> Vec<Shape> {
    let origin = match kind {
        BoardKind::Tkl => 0.,
        BoardKind::Full => 1.25,
    };
    let mut shapes = Vec::new();
    match kind {
        BoardKind::Tkl => shapes.extend(tkl_strip()),
        BoardKind::Full => {
            shapes.extend(g_column());
            shapes.extend(full_strip(origin));
        }
    }
    shapes.extend(main_block(origin));
    if kind == BoardKind::Full {
        shapes.extend(numpad(19.75));
    }
    shapes
}

fn shape(id: Option<u16>, x: f32, y: f32, w: f32, h: f32, label: &'static str) -> Shape {
    Shape {
        id,
        x,
        y,
        w,
        h,
        round: false,
        label,
    }
}

fn circle(x: f32, y: f32, d: f32) -> Shape {
    Shape {
        id: None,
        x,
        y,
        w: d,
        h: d,
        round: true,
        label: "",
    }
}

fn step_f<T: TryInto<u16>>(index: T) -> f32 {
    f32::from(index.try_into().unwrap_or(0))
}

fn step_id<T: TryInto<u16>>(index: T) -> u16 {
    index.try_into().unwrap_or(0)
}

/// Logo pill, four circles, indicator plate, battery light, four media
/// circles, volume roller. None of these take a per-key color.
fn tkl_strip() -> Vec<Shape> {
    let mut strip = vec![shape(None, 0.15, 0.2, 1.6, 0.6, "")];
    for index in 0..4 {
        strip.push(circle(2.15 + step_f(index), 0.22, 0.56));
    }
    strip.push(shape(None, 6.6, 0.22, 1.8, 0.56, ""));
    strip.push(circle(9.05, 0.28, 0.4));
    for index in 0..4 {
        strip.push(circle(11.2 + step_f(index), 0.22, 0.56));
    }
    strip.push(shape(None, 15.35, 0.18, 2.7, 0.64, ""));
    strip
}

/// G6–G9 over F1–F4, then the roller and four media circles over the numpad.
fn full_strip(origin: f32) -> Vec<Shape> {
    let mut strip = Vec::new();
    for (index, label) in ["G6", "G7", "G8", "G9"].into_iter().enumerate() {
        let x = origin + 2.1 + step_f(index);
        strip.push(shape(Some(185 + step_id(index)), x, 0.18, 0.8, 0.64, label));
    }
    strip.push(shape(None, 19.85, 0.18, 1.1, 0.64, ""));
    for index in 0..4 {
        strip.push(circle(21.15 + step_f(index) * 0.62, 0.22, 0.52));
    }
    strip
}

/// G1–G5 down the left column, aligned with the number row through the bottom.
fn g_column() -> Vec<Shape> {
    let rows = [2.25, 3.25, 4.25, 5.25, 6.25];
    rows.iter()
        .enumerate()
        .map(|(index, y)| {
            let label = match index {
                0 => "G1",
                1 => "G2",
                2 => "G3",
                3 => "G4",
                _ => "G5",
            };
            shape(Some(180 + step_id(index)), 0.1, *y, 1.05, 1.0, label)
        })
        .collect()
}

fn main_block(origin: f32) -> Vec<Shape> {
    let mut keys = Vec::new();
    // Function row sits under the strip.
    keys.push(shape(Some(38), origin, 1.0, 1.0, 1.0, "Esc"));
    for (index, label) in ["F1", "F2", "F3", "F4"].iter().enumerate() {
        keys.push(shape(
            Some(55 + step_id(index)),
            origin + 2. + step_f(index),
            1.0,
            1.0,
            1.0,
            label,
        ));
    }
    for (index, label) in ["F5", "F6", "F7", "F8"].iter().enumerate() {
        keys.push(shape(
            Some(59 + step_id(index)),
            origin + 6.5 + step_f(index),
            1.0,
            1.0,
            1.0,
            label,
        ));
    }
    for (index, label) in ["F9", "F10", "F11", "F12"].iter().enumerate() {
        keys.push(shape(
            Some(63 + step_id(index)),
            origin + 11. + step_f(index),
            1.0,
            1.0,
            1.0,
            label,
        ));
    }
    for (index, (id, label)) in [(67, "PrtSc"), (68, "ScrLk"), (69, "Pause")]
        .into_iter()
        .enumerate()
    {
        keys.push(shape(
            Some(id),
            origin + 15.25 + step_f(index),
            1.0,
            1.0,
            1.0,
            label,
        ));
    }

    let number = [
        (50, "`", 1.0),
        (27, "1", 1.0),
        (28, "2", 1.0),
        (29, "3", 1.0),
        (30, "4", 1.0),
        (31, "5", 1.0),
        (32, "6", 1.0),
        (33, "7", 1.0),
        (34, "8", 1.0),
        (35, "9", 1.0),
        (36, "0", 1.0),
        (42, "-", 1.0),
        (43, "=", 1.0),
        (39, "Back", 2.0),
    ];
    place_row(&mut keys, origin, 2.25, &number);
    for (index, (id, label)) in [(70, "Ins"), (71, "Home"), (72, "PgUp")]
        .into_iter()
        .enumerate()
    {
        keys.push(shape(
            Some(id),
            origin + 15.25 + step_f(index),
            2.25,
            1.0,
            1.0,
            label,
        ));
    }
    for (index, (id, label)) in [(73, "Del"), (74, "End"), (75, "PgDn")]
        .into_iter()
        .enumerate()
    {
        keys.push(shape(
            Some(id),
            origin + 15.25 + step_f(index),
            3.25,
            1.0,
            1.0,
            label,
        ));
    }
    alpha_rows(&mut keys, origin);
    keys.push(shape(Some(79), origin + 16.25, 5.25, 1.0, 1.0, "↑"));
    keys.push(shape(Some(77), origin + 15.25, 6.25, 1.0, 1.0, "←"));
    keys.push(shape(Some(78), origin + 16.25, 6.25, 1.0, 1.0, "↓"));
    keys.push(shape(Some(76), origin + 17.25, 6.25, 1.0, 1.0, "→"));
    keys
}

/// Letter rows with the HID-usage-minus-3 ids. Built separately so a bad
/// hand table cannot ship.
fn alpha_rows(keys: &mut Vec<Shape>, origin: f32) {
    let qwer = [
        (40_u16, "Tab", 1.5_f32),
        (hid(0x14), "Q", 1.0),
        (hid(0x1A), "W", 1.0),
        (hid(0x08), "E", 1.0),
        (hid(0x15), "R", 1.0),
        (hid(0x17), "T", 1.0),
        (hid(0x1C), "Y", 1.0),
        (hid(0x18), "U", 1.0),
        (hid(0x0C), "I", 1.0),
        (hid(0x12), "O", 1.0),
        (hid(0x13), "P", 1.0),
        (44, "[", 1.0),
        (45, "]", 1.0),
        (46, "\\", 1.5),
    ];
    place_row(keys, origin, 3.25, &qwer);
    let asdf = [
        (54, "Caps", 1.75),
        (hid(0x04), "A", 1.0),
        (hid(0x16), "S", 1.0),
        (hid(0x07), "D", 1.0),
        (hid(0x09), "F", 1.0),
        (hid(0x0A), "G", 1.0),
        (hid(0x0B), "H", 1.0),
        (hid(0x0D), "J", 1.0),
        (hid(0x0E), "K", 1.0),
        (hid(0x0F), "L", 1.0),
        (48, ";", 1.0),
        (49, "'", 1.0),
        (37, "Enter", 2.25),
    ];
    place_row(keys, origin, 4.25, &asdf);
    let zxcv = [
        (hid(0xE1), "Shift", 2.25),
        (hid(0x1D), "Z", 1.0),
        (hid(0x1B), "X", 1.0),
        (hid(0x06), "C", 1.0),
        (hid(0x19), "V", 1.0),
        (hid(0x05), "B", 1.0),
        (hid(0x11), "N", 1.0),
        (hid(0x10), "M", 1.0),
        (51, ",", 1.0),
        (52, ".", 1.0),
        (53, "/", 1.0),
        (hid(0xE5), "Shift", 2.75),
    ];
    place_row(keys, origin, 5.25, &zxcv);
    // Fn has no id in this map, so it is not selectable and not sent.
    let bottom = [
        (hid(0xE0), "Ctrl", 1.25),
        (hid(0xE3), "Win", 1.25),
        (hid(0xE2), "Alt", 1.25),
        (41, "", 6.25),
        (hid(0xE6), "Alt", 1.25),
        (0, "Fn", 1.25),
        (99, "Menu", 1.25),
        (hid(0xE4), "Ctrl", 1.25),
    ];
    place_row(keys, origin, 6.25, &bottom);
}

const fn hid(usage: u16) -> u16 {
    usage - 3
}

fn place_row(keys: &mut Vec<Shape>, origin: f32, y: f32, row: &[(u16, &'static str, f32)]) {
    let mut x = origin;
    for &(id, label, w) in row {
        let key_id = (id != 0).then_some(id);
        keys.push(shape(key_id, x, y, w, 1.0, label));
        x += w;
    }
}

fn numpad(x0: f32) -> Vec<Shape> {
    // USB HID keypad block 0x53–0x63, minus 3, so NumLock is 80 and "." is 96.
    let checked = [
        (hid(0x53), "Num", 0., 2.25, 1., 1.),
        (hid(0x54), "/", 1., 2.25, 1., 1.),
        (hid(0x55), "*", 2., 2.25, 1., 1.),
        (hid(0x56), "-", 3., 2.25, 1., 1.),
        (hid(0x5F), "7", 0., 3.25, 1., 1.),
        (hid(0x60), "8", 1., 3.25, 1., 1.),
        (hid(0x61), "9", 2., 3.25, 1., 1.),
        (hid(0x57), "+", 3., 3.25, 1., 2.),
        (hid(0x5C), "4", 0., 4.25, 1., 1.),
        (hid(0x5D), "5", 1., 4.25, 1., 1.),
        (hid(0x5E), "6", 2., 4.25, 1., 1.),
        (hid(0x59), "1", 0., 5.25, 1., 1.),
        (hid(0x5A), "2", 1., 5.25, 1., 1.),
        (hid(0x5B), "3", 2., 5.25, 1., 1.),
        (hid(0x58), "Ent", 3., 5.25, 1., 2.),
        (hid(0x62), "0", 0., 6.25, 2., 1.),
        (hid(0x63), ".", 2., 6.25, 1., 1.),
    ];
    checked
        .into_iter()
        .map(|(id, label, dx, y, w, h)| shape(Some(id), x0 + dx, y, w, h, label))
        .collect()
}

/// Ids in a shortcut chip.
#[must_use]
pub(crate) fn chip_ids(chip: Chip, kind: BoardKind) -> Vec<u16> {
    match chip {
        Chip::All => shapes(kind).iter().filter_map(|shape| shape.id).collect(),
        Chip::Wasd => vec![hid(0x1A), hid(0x04), hid(0x16), hid(0x07)],
        Chip::Arrows => vec![hid(0x50), hid(0x51), hid(0x52), hid(0x4F)],
        Chip::FRow => (0..12).map(|index| hid(0x3A) + index).collect(),
        Chip::Numbers => (0..10).map(|index| hid(0x1E) + index).collect(),
        Chip::Modifiers => (221..=228).collect(),
        Chip::Numpad => (80..=96).collect(),
        Chip::GKeys => (180..=188).collect(),
    }
}

/// A per-key shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Chip {
    All,
    Wasd,
    Arrows,
    FRow,
    Numbers,
    Modifiers,
    Numpad,
    GKeys,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_boards_have_the_specified_size() {
        assert!((width(BoardKind::Tkl) - 18.25).abs() < f32::EPSILON);
        assert!((width(BoardKind::Full) - 23.75).abs() < f32::EPSILON);
        assert!((height() - 7.25).abs() < f32::EPSILON);
    }

    #[test]
    fn letter_ids_are_the_hid_usage_minus_three() {
        let full = shapes(BoardKind::Full);
        let id = |label: &str| {
            full.iter()
                .find(|shape| shape.label == label)
                .and_then(|shape| shape.id)
        };
        assert_eq!(id("A"), Some(1));
        assert_eq!(id("W"), Some(23));
        assert_eq!(id("S"), Some(19));
        assert_eq!(id("D"), Some(4));
        assert_eq!(id("Num"), Some(80));
        let decimal = full
            .iter()
            .find(|shape| shape.label == "." && shape.x > 18.);
        assert_eq!(decimal.and_then(|shape| shape.id), Some(96));
    }

    #[test]
    fn the_full_board_adds_the_g_keys_and_the_numpad() {
        let full = shapes(BoardKind::Full);
        assert!(full.iter().any(|shape| shape.id == Some(180)));
        assert!(full.iter().any(|shape| shape.id == Some(188)));
        assert!(full.iter().any(|shape| shape.id == Some(96)));
        let tkl = shapes(BoardKind::Tkl);
        assert!(tkl.iter().all(|shape| shape.id != Some(180)));
        assert!(tkl.iter().any(|shape| shape.round));
    }

    #[test]
    fn nothing_draws_past_the_board() {
        for kind in [BoardKind::Tkl, BoardKind::Full] {
            for shape in shapes(kind) {
                assert!(
                    shape.x + shape.w <= width(kind) + 0.05,
                    "{kind:?} {shape:?}"
                );
                assert!(shape.y + shape.h <= height() + 0.05);
            }
        }
    }
}
