//! Lighting panel for a G915 X (`0x8071` version 4).
//!
//! Other RGB keyboards keep [`super::keyboard_rgb`]. This panel never writes
//! EEPROM: effects go through the existing `set_lighting`, timeouts through
//! the live `0x8071` config, and brightness (`0x8040`) is only displayed.

mod board;
mod device;

use std::collections::BTreeSet;

use gpui::{
    App, AppContext as _, Context, Entity, Hsla, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Rgba, Styled, Subscription, Window, div, prelude::FluentBuilder as _,
    px, rems, rgb,
};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::select::{SelectEvent, SelectItem, SelectState};
use gpui_kit::component::slider::Slider;
use gpui_kit::component::{
    Disableable as _, Icon, IconName, IndexPath, Selectable as _,
    button::{Button, ButtonGroup},
    h_flex, v_flex,
};
use openlogi_core::color::Rgb;
use openlogi_core::config::{
    KeyboardFormat, KeyboardIdentity, KeyboardLayoutSetting, LayoutResolution, Lighting,
    LightingEffect, LightingZone, PerKeyBase, PerKeyLighting, TIMEOUT_NEVER,
    power_timeouts_ordered, resolve_keyboard_layout, shows_rgb_effects_v4_panel,
};
use openlogi_core::hid::DeviceRoute;

use crate::state::{AppState, DeviceRecord, StateEvent};
use crate::ui::commit_slider::{CommitSlider, SliderRange};
use crate::ui::components::Toggle;
use crate::ui::components::{MenuRow, PanelCard, Pill, control_select, toggle_row};
use crate::ui::slider_row::SliderRow;
use crate::ui::theme::{self, Palette, SelectableStyle as _, Typography as _};

pub(crate) use device::device_cards;

use board::{BoardKind, Chip, PageScale, Shape};

/// Whether `record` is a known G915 X, so the new panel replaces the old one.
#[must_use]
pub(crate) fn shows_panel(record: &DeviceRecord) -> bool {
    let ids = model_ids(record);
    shows_rgb_effects_v4_panel(&identity(record, &ids, None))
}

fn model_ids(record: &DeviceRecord) -> Vec<u16> {
    let mut ids = Vec::new();
    if let Some(info) = &record.model_info {
        ids.extend(info.model_ids.iter().copied().filter(|id| *id != 0));
    }
    if let Some(DeviceRoute::Direct { product_id, .. }) = record.route.as_ref() {
        ids.push(*product_id);
    }
    ids
}

fn identity<'a>(
    record: &'a DeviceRecord,
    ids: &'a [u16],
    g_key_ids_present: Option<bool>,
) -> KeyboardIdentity<'a> {
    KeyboardIdentity {
        codename: record.codename.as_deref(),
        model_name: Some(record.model_name.as_str()),
        wpid: record.wpid,
        model_ids: ids,
        g_key_ids_present,
    }
}

/// The board the lighting tab should draw for the active device.
#[must_use]
pub(crate) fn current_board(cx: &App) -> (BoardKind, LayoutResolution) {
    let Some(record) = AppState::try_read(cx).and_then(AppState::current_record) else {
        return (BoardKind::Tkl, LayoutResolution::Unrecognized);
    };
    let ids = model_ids(record);
    let setting =
        AppState::try_read(cx).map_or(KeyboardLayoutSetting::Auto, AppState::keyboard_layout);
    let resolution = resolve_keyboard_layout(&identity(record, &ids, None), setting);
    let kind = match resolution.format() {
        KeyboardFormat::Tkl => BoardKind::Tkl,
        KeyboardFormat::Full => BoardKind::Full,
    };
    (kind, resolution)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Effects,
    PerKey,
    Power,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    Keys,
    Logo,
}

#[derive(Clone)]
struct DirectionOption {
    value: u8,
}

impl SelectItem for DirectionOption {
    type Value = u8;

    fn title(&self) -> gpui::SharedString {
        if self.value == 0 {
            tr!("lighting.direction_all")
        } else {
            tr!("lighting.direction_n", n => self.value)
        }
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
}

pub(crate) struct G915Panel {
    page: Page,
    zone: Zone,
    selected: BTreeSet<u16>,
    /// Drag-select is on. Click selects or paints when this is false.
    drag: bool,
    anchor: Option<u16>,
    brush: Rgb,
    confirm_reset: bool,
    direction: Entity<SelectState<Vec<DirectionOption>>>,
    picker: Entity<ColorPickerState>,
    brightness: CommitSlider<u8>,
    speed: CommitSlider<u8>,
    saturation: CommitSlider<u8>,
    intensity: CommitSlider<u8>,
    _obs: Vec<Subscription>,
}

impl G915Panel {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let lighting = AppState::try_read(cx).map_or_else(Lighting::default, AppState::lighting);
        let options: Vec<_> = (0..=8).map(|value| DirectionOption { value }).collect();
        let selected = IndexPath::default().row(usize::from(lighting.effect_direction.min(8)));
        let direction = cx.new(|cx| SelectState::new(options, Some(selected), window, cx));
        cx.subscribe(&direction, |this, direction, event: &SelectEvent<_>, cx| {
            if !matches!(event, SelectEvent::Confirm(_)) {
                return;
            }
            let Some(value) = direction.read(cx).selected_value().copied() else {
                return;
            };
            let _ = this;
            edit_lighting(cx, |lighting| lighting.effect_direction = value);
        })
        .detach();
        let picker = cx.new(|cx| ColorPickerState::new(window, cx));
        cx.subscribe(&picker, |this, _, event: &ColorPickerEvent, cx| {
            if let ColorPickerEvent::Change(Some(color)) = event {
                this.brush = rgb_of(*color);
                this.paint_selection(cx);
            }
        })
        .detach();
        let brightness = CommitSlider::new(
            SliderRange::new(0, 100).step(5.),
            lighting.brightness,
            cx,
            |_, value, cx| edit_lighting(cx, |lighting| lighting.brightness = value),
        );
        let speed = CommitSlider::new(
            SliderRange::new(0, 38),
            speed_index(lighting.effect_period_ms),
            cx,
            |_, index, cx| {
                edit_lighting(cx, |lighting| {
                    lighting.effect_period_ms = period_from_index(lighting.effect, index);
                });
            },
        );
        let saturation = CommitSlider::new(
            SliderRange::new(0, 100),
            saturation_percent(lighting.effect_saturation),
            cx,
            |_, percent, cx| {
                edit_lighting(cx, |lighting| {
                    lighting.effect_saturation =
                        u8::try_from(u16::from(percent) * 255 / 100).unwrap_or(255);
                });
            },
        );
        let intensity = CommitSlider::new(
            SliderRange::new(1, 100),
            shown_intensity(lighting.effect_intensity),
            cx,
            |_, value, cx| edit_lighting(cx, |lighting| lighting.effect_intensity = value),
        );
        let obs = AppState::repaint_on(cx, |event| {
            matches!(
                event,
                StateEvent::LightingChanged(_)
                    | StateEvent::DeviceConfigChanged(_)
                    | StateEvent::KeyboardLightingChanged(_)
                    | StateEvent::SettingsChanged
                    | StateEvent::InventoryChanged
                    | StateEvent::DeviceSelected(_)
                    | StateEvent::AgentChanged
            )
        });
        Self {
            page: Page::Effects,
            zone: Zone::Keys,
            selected: BTreeSet::new(),
            drag: false,
            anchor: None,
            brush: lighting.color,
            confirm_reset: false,
            direction,
            picker,
            brightness,
            speed,
            saturation,
            intensity,
            _obs: vec![obs],
        }
    }

    fn paint_selection(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            cx.notify();
            return;
        }
        let ids: Vec<_> = self.selected.iter().copied().collect();
        let color = self.brush;
        edit_lighting(cx, move |lighting| {
            let per_key = lighting.per_key.get_or_insert_with(PerKeyLighting::default);
            for id in ids {
                per_key.keys.insert(id, color);
            }
            lighting.effect = LightingEffect::Static;
            lighting.enabled = true;
        });
    }

    fn on_key(&mut self, id: u16, cx: &mut Context<Self>) {
        if self.drag {
            self.anchor = Some(id);
            self.selected = [id].into_iter().collect();
            cx.notify();
            return;
        }
        if self.selected.is_empty() {
            self.selected.insert(id);
            self.paint_selection(cx);
            self.selected.clear();
            return;
        }
        if self.selected.contains(&id) {
            self.selected.remove(&id);
        } else {
            self.selected.insert(id);
        }
        cx.notify();
    }

    fn page_bar(page: Page, cx: &mut Context<Self>) -> impl IntoElement {
        ButtonGroup::new("g915-pages")
            .child(Self::page_button(
                "g915-effects",
                tr!("lighting.page_effects"),
                page == Page::Effects,
                Page::Effects,
                cx,
            ))
            .child(Self::page_button(
                "g915-per-key",
                tr!("lighting.page_per_key"),
                page == Page::PerKey,
                Page::PerKey,
                cx,
            ))
            .child(Self::page_button(
                "g915-power",
                tr!("lighting.page_power"),
                page == Page::Power,
                Page::Power,
                cx,
            ))
    }

    fn page_button(
        id: &'static str,
        label: gpui::SharedString,
        selected: bool,
        page: Page,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(id)
            .label(label)
            .selected(selected)
            .selected_segment(selected, cx)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page = page;
                cx.notify();
            }))
    }

    fn effects(
        &self,
        kind: BoardKind,
        lighting: &Lighting,
        online: bool,
        pal: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let effect = shown_effect(lighting);
        h_flex()
            .w_full()
            .items_start()
            .gap_3()
            .child(
                div()
                    .w(rems(17.))
                    .flex_shrink_0()
                    .child(effect_card(effect, self.zone, lighting, cx)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(self.preview_card(kind, lighting, online, PageScale::Effects, pal, cx))
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .gap_3()
                            .child(self.effect_controls(lighting, pal, cx))
                            .child(self.brightness_card(lighting, pal, cx)),
                    ),
            )
    }

    fn preview_card(
        &self,
        kind: BoardKind,
        lighting: &Lighting,
        online: bool,
        scale: PageScale,
        pal: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let zone = self.zone;
        PanelCard::new(
            "",
            Icon::new(IconName::Palette),
            v_flex().gap_2().child(self.zone_bar(lighting, cx)).child(
                div()
                    .when(!online, |board| board.opacity(0.5))
                    .child(draw_board(
                        kind,
                        scale,
                        &Face {
                            lighting,
                            zone,
                            selected: &self.selected,
                            per_key: false,
                            pal,
                        },
                        cx,
                    )),
            ),
        )
    }

    fn zone_bar(&self, lighting: &Lighting, cx: &mut Context<Self>) -> impl IntoElement {
        let follows = lighting.zones.logo.is_none();
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(
                ButtonGroup::new("g915-zone")
                    .child(
                        Button::new("g915-zone-label")
                            .label(tr!("lighting.zone"))
                            .disabled(true),
                    )
                    .child(
                        Button::new("g915-zone-keys")
                            .label(tr!("lighting.zone_keys"))
                            .selected(self.zone == Zone::Keys)
                            .selected_segment(self.zone == Zone::Keys, cx)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zone = Zone::Keys;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("g915-zone-logo")
                            .label(tr!("lighting.zone_logo"))
                            .selected(self.zone == Zone::Logo)
                            .selected_segment(self.zone == Zone::Logo, cx)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.zone = Zone::Logo;
                                cx.notify();
                            })),
                    ),
            )
            .child(toggle_row(
                "logo-follows",
                theme::palette(cx),
                tr!("lighting.logo_follows_keys"),
                gpui::SharedString::default(),
                Toggle::new("logo-follows-toggle")
                    .selected(follows)
                    .on_change(|on, _, cx| {
                        edit_lighting(cx, |lighting| {
                            if *on {
                                lighting.zones.logo = None;
                            } else if lighting.zones.logo.is_none() {
                                lighting.zones.logo = Some(LightingZone::default());
                            }
                        });
                    }),
            ))
    }

    fn effect_controls(
        &self,
        lighting: &Lighting,
        pal: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let period = lighting.effect_period_ms;
        let effect = lighting.effect;
        PanelCard::new(
            effect_label(shown_effect(lighting)),
            Icon::new(IconName::Palette),
            v_flex()
                .gap_3()
                .when(shows_speed(effect), |column| {
                    column
                        .child(
                            SliderRow::new(
                                tr!("lighting.speed"),
                                Slider::new(self.speed.slider()).horizontal(),
                            )
                            .value(speed_label(effect, period), ["20.0 s"]),
                        )
                        .child(
                            div()
                                .text_caption()
                                .text_color(pal.text_muted)
                                .child(speed_hint(effect)),
                        )
                })
                .when(effect == LightingEffect::Wave, |column| {
                    column.child(
                        v_flex()
                            .gap_1()
                            .child(div().text_body().child(tr!("lighting.direction")))
                            .child(control_select(&self.direction).w(px(220.))),
                    )
                })
                .when(shows_color_sliders(effect), |column| {
                    column
                        .child(
                            SliderRow::new(
                                tr!("lighting.saturation"),
                                Slider::new(self.saturation.slider()).horizontal(),
                            )
                            .value(
                                format!("{}%", saturation_percent(lighting.effect_saturation)),
                                ["100%"],
                            ),
                        )
                        .child(
                            SliderRow::new(
                                tr!("lighting.intensity"),
                                Slider::new(self.intensity.slider()).horizontal(),
                            )
                            .value(
                                format!("{}%", shown_intensity(lighting.effect_intensity)),
                                ["100%"],
                            ),
                        )
                })
                .when(effect == LightingEffect::Static, |column| {
                    column.child(transition_row(lighting.effect_ramp, cx))
                }),
        )
    }

    fn brightness_card(&self, lighting: &Lighting, pal: Palette, cx: &App) -> impl IntoElement {
        let reading = keyboard_reading(cx);
        let keyboard = reading.and_then(|reading| reading.brightness_percent);
        PanelCard::new(
            tr!("camera.brightness"),
            Icon::new(IconName::Sun),
            v_flex()
                .gap_3()
                .child(
                    SliderRow::new(
                        tr!("camera.brightness"),
                        Slider::new(self.brightness.slider()).horizontal(),
                    )
                    .value(
                        format!("{}%", self.brightness.shown(lighting.brightness)),
                        ["100%"],
                    ),
                )
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(tr!("lighting.brightness_description")),
                )
                .child(
                    div()
                        .text_subheading()
                        .child(tr!("lighting.keyboard_brightness")),
                )
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(tr!("lighting.keyboard_brightness_read_only")),
                )
                .child(div().text_body().child(match keyboard {
                    Some(percent) => tr!("lighting.percent", percent => percent).to_string(),
                    None => tr!("lighting.reading").to_string(),
                }))
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(tr!("lighting.keyboard_brightness_description")),
                )
                .when(keyboard_read_failed(cx), |column| {
                    column.child(
                        Button::new("g915-retry-reading")
                            .label(tr!("lighting.retry"))
                            .on_click(|_, _, cx| {
                                AppState::apply(cx, AppState::retry_keyboard_lighting);
                            }),
                    )
                }),
        )
    }

    fn per_key(
        &mut self,
        kind: BoardKind,
        lighting: &Lighting,
        online: bool,
        pal: Palette,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let count = self.selected.len();
        v_flex()
            .w_full()
            .gap_3()
            .child(self.shortcut_bar(kind, count, cx))
            .child(
                div()
                    .when(!online, |board| board.opacity(0.5))
                    .child(draw_board(
                        kind,
                        PageScale::PerKey,
                        &Face {
                            lighting,
                            zone: Zone::Keys,
                            selected: &self.selected,
                            per_key: true,
                            pal,
                        },
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap_3()
                    .child(self.color_card(pal, cx))
                    .child(self.saved_card(lighting, pal, cx)),
            )
    }

    fn shortcut_bar(
        &self,
        kind: BoardKind,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let chips = [
            (Chip::All, tr!("lighting.chip_all")),
            (Chip::Wasd, tr!("lighting.chip_wasd")),
            (Chip::Arrows, tr!("lighting.chip_arrows")),
            (Chip::FRow, tr!("lighting.chip_f_row")),
            (
                Chip::Numbers,
                if kind == BoardKind::Full {
                    tr!("lighting.chip_numbers")
                } else {
                    tr!("lighting.chip_number_row")
                },
            ),
            (Chip::Modifiers, tr!("lighting.chip_modifiers")),
        ];
        let panel = cx.entity();
        h_flex()
            .w_full()
            .gap_1()
            .items_center()
            .flex_wrap()
            .child(mode_button(
                "g915-click",
                tr!("lighting.select_click"),
                !self.drag,
                false,
                cx,
            ))
            .child(mode_button(
                "g915-drag",
                tr!("lighting.select_drag"),
                self.drag,
                true,
                cx,
            ))
            .children(
                chips
                    .into_iter()
                    .map(|(chip, label)| chip_button(kind, chip, label, panel.clone())),
            )
            .when(kind == BoardKind::Full, |row| {
                row.child(chip_button(
                    kind,
                    Chip::Numpad,
                    tr!("lighting.chip_numpad"),
                    panel.clone(),
                ))
                .child(chip_button(
                    kind,
                    Chip::GKeys,
                    tr!("lighting.chip_g_keys"),
                    panel.clone(),
                ))
            })
            .child(div().flex_1())
            .child(
                div()
                    .text_caption()
                    .child(tr!("lighting.keys_selected", count => count)),
            )
            .child(
                Button::new("g915-clear-selection")
                    .label(tr!("lighting.clear"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected.clear();
                        cx.notify();
                    })),
            )
    }

    fn color_card(&self, pal: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let brush = self.brush;
        PanelCard::new(
            tr!("lighting.color_for_selected_keys"),
            Icon::new(IconName::Palette),
            v_flex()
                .gap_2()
                .child(ColorPicker::new(&self.picker))
                .child({
                    let panel = cx.entity();
                    h_flex().gap_1().flex_wrap().children(
                        PALETTE.iter().copied().map(move |color| {
                            swatch_button(color, color == brush, pal, panel.clone())
                        }),
                    )
                }),
        )
    }

    fn saved_card(
        &self,
        lighting: &Lighting,
        pal: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let saved = AppState::try_read(cx).map_or(Vec::new(), AppState::lighting_saved_colors);
        let base = lighting
            .per_key
            .as_ref()
            .map_or(PerKeyBase::Static, |per_key| per_key.base);
        PanelCard::new(
            tr!("lighting.saved_colors"),
            Icon::new(IconName::Palette),
            v_flex()
                .gap_2()
                .child(
                    {
                        let panel = cx.entity();
                        h_flex().gap_1().flex_wrap().children(
                            saved
                                .iter()
                                .copied()
                                .map(move |color| swatch_button(color, false, pal, panel.clone())),
                        )
                    }
                    .child(Button::new("g915-save-color").label("+").on_click(
                        cx.listener(|this, _, _, cx| {
                            let color = this.brush;
                            AppState::apply(cx, |state| state.save_lighting_color(color));
                        }),
                    )),
                )
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(tr!("lighting.saved_colors_description")),
                )
                .child(div().text_body().child(tr!("lighting.keys_without_color")))
                .child(
                    div()
                        .text_caption()
                        .text_color(pal.text_muted)
                        .child(tr!("lighting.keys_without_color_hint")),
                )
                .child(
                    ButtonGroup::new("g915-base")
                        .child(
                            Button::new("g915-base-static")
                                .label(tr!("lighting.effect_static"))
                                .selected(base == PerKeyBase::Static)
                                .selected_segment(base == PerKeyBase::Static, cx)
                                .on_click(|_, _, cx| {
                                    edit_lighting(cx, |lighting| {
                                        let per_key = lighting
                                            .per_key
                                            .get_or_insert_with(PerKeyLighting::default);
                                        per_key.base = PerKeyBase::Static;
                                    });
                                }),
                        )
                        .child(
                            Button::new("g915-base-off")
                                .label(tr!("lighting.effect_off"))
                                .selected(base == PerKeyBase::Off)
                                .selected_segment(base == PerKeyBase::Off, cx)
                                .on_click(|_, _, cx| {
                                    edit_lighting(cx, |lighting| {
                                        let per_key = lighting
                                            .per_key
                                            .get_or_insert_with(PerKeyLighting::default);
                                        per_key.base = PerKeyBase::Off;
                                    });
                                }),
                        ),
                )
                .child(
                    Button::new("g915-reset")
                        .label(if self.confirm_reset {
                            tr!("lighting.reset_confirm")
                        } else {
                            tr!("lighting.reset_all_keys")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.confirm_reset {
                                this.confirm_reset = false;
                                edit_lighting(cx, |lighting| lighting.per_key = None);
                            } else {
                                this.confirm_reset = true;
                                cx.notify();
                            }
                        })),
                ),
        )
    }

    fn power(kind: BoardKind, pal: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (idle, sleep) = configured_timeouts(cx);
        h_flex()
            .w_full()
            .items_start()
            .gap_3()
            .child(power_card(idle, sleep, pal, cx))
            .child(what_happens(kind, idle, sleep, pal, cx))
    }
}

impl Render for G915Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pal = theme::palette(cx);
        let lighting = AppState::try_read(cx).map_or_else(Lighting::default, AppState::lighting);
        self.brightness.sync(lighting.brightness, window, cx);
        self.speed
            .sync(speed_index(lighting.effect_period_ms), window, cx);
        self.saturation
            .sync(saturation_percent(lighting.effect_saturation), window, cx);
        self.intensity
            .sync(shown_intensity(lighting.effect_intensity), window, cx);
        let (kind, resolution) = current_board(cx);
        let online = AppState::try_read(cx)
            .and_then(AppState::current_record)
            .is_some_and(DeviceRecord::is_online);
        let page = self.page;
        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(Self::page_bar(page, cx))
                    .child(
                        div()
                            .text_caption()
                            .text_color(pal.text_muted)
                            .child(tr!("lighting.keyboard_lighting_description")),
                    ),
            )
            .child(match page {
                Page::Effects => self
                    .effects(kind, &lighting, online, pal, cx)
                    .into_any_element(),
                Page::PerKey => self
                    .per_key(kind, &lighting, online, pal, window, cx)
                    .into_any_element(),
                Page::Power => Self::power(kind, pal, cx).into_any_element(),
            })
            .when(
                matches!(resolution, LayoutResolution::Unrecognized),
                |column| {
                    column.child(
                        div()
                            .text_caption()
                            .text_color(pal.text_muted)
                            .child(tr!("lighting.layout_unknown_note")),
                    )
                },
            )
    }
}

fn edit_lighting(cx: &mut App, change: impl FnOnce(&mut Lighting)) {
    AppState::apply(cx, |state| {
        let mut lighting = state.lighting();
        change(&mut lighting);
        state.commit_lighting(lighting)
    });
}

fn rgb_of(color: Hsla) -> Rgb {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped"
    )]
    fn channel(value: f32) -> u8 {
        (value.clamp(0., 1.) * 255.).round() as u8
    }
    let color = Rgba::from(color);
    Rgb::new(channel(color.r), channel(color.g), channel(color.b))
}

fn speed_index(period_ms: u16) -> u8 {
    if period_ms == 0 {
        return 30;
    }
    let seconds = f32::from(period_ms) / 1000.;
    let index = (20. - seconds.clamp(1., 20.)) / 0.5;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "index is 0..=38"
    )]
    let index = index.round() as u16;
    u8::try_from(index).unwrap_or(0).min(38)
}

fn period_from_index(effect: LightingEffect, index: u8) -> u16 {
    if effect == LightingEffect::Ripple {
        let ms = 200 - u16::from(index) * (198 / 38);
        return ms.clamp(2, 200);
    }
    let seconds = 20. - f32::from(index) * 0.5;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "1s..=20s fits u16"
    )]
    {
        (seconds * 1000.).round() as u16
    }
}

fn saturation_percent(stored: u8) -> u8 {
    u8::try_from(u16::from(stored) * 100 / 255).unwrap_or(100)
}

fn shown_intensity(stored: u8) -> u8 {
    if stored == 0 { 100 } else { stored }
}

const PALETTE: &[Rgb] = &[
    Rgb::new(0xff, 0x3b, 0x30),
    Rgb::new(0xff, 0x95, 0x00),
    Rgb::new(0xff, 0xcc, 0x00),
    Rgb::new(0x34, 0xc7, 0x59),
    Rgb::new(0x00, 0xc7, 0xbe),
    Rgb::new(0x00, 0x7a, 0xff),
    Rgb::new(0x58, 0x56, 0xd6),
    Rgb::new(0xaf, 0x52, 0xde),
    Rgb::WHITE,
];

fn shown_effect(lighting: &Lighting) -> LightingEffect {
    if !lighting.enabled || lighting.effect == LightingEffect::Onboard {
        LightingEffect::Onboard
    } else {
        lighting.effect
    }
}

fn shows_speed(effect: LightingEffect) -> bool {
    matches!(
        effect,
        LightingEffect::Breathe
            | LightingEffect::Cycle
            | LightingEffect::Wave
            | LightingEffect::Ripple
    )
}

fn shows_color_sliders(effect: LightingEffect) -> bool {
    matches!(
        effect,
        LightingEffect::Wave | LightingEffect::Ripple | LightingEffect::Cycle
    )
}

fn effect_label(effect: LightingEffect) -> gpui::SharedString {
    match effect {
        LightingEffect::Static => tr!("lighting.effect_static"),
        LightingEffect::Breathe => tr!("lighting.effect_breathing"),
        LightingEffect::Cycle => tr!("lighting.effect_cycle"),
        LightingEffect::Wave => tr!("lighting.effect_wave"),
        LightingEffect::Ripple => tr!("lighting.effect_ripple"),
        LightingEffect::Disabled => tr!("lighting.effect_off"),
        LightingEffect::Onboard => tr!("lighting.effect_onboard"),
    }
}

fn speed_label(effect: LightingEffect, period_ms: u16) -> String {
    if period_ms == 0 {
        return tr!("lighting.speed_default").to_string();
    }
    if effect == LightingEffect::Ripple {
        format!("{period_ms} ms")
    } else {
        format!("{:.1} s", f32::from(period_ms) / 1000.)
    }
}

fn speed_hint(effect: LightingEffect) -> gpui::SharedString {
    match effect {
        LightingEffect::Disabled => tr!("lighting.effect_off_description"),
        LightingEffect::Onboard => tr!("lighting.effect_onboard_description"),
        LightingEffect::Ripple => tr!("lighting.speed_ripple"),
        _ => tr!("lighting.speed_description"),
    }
}

fn effect_card(
    effect: LightingEffect,
    zone: Zone,
    lighting: &Lighting,
    cx: &mut Context<G915Panel>,
) -> impl IntoElement {
    let choices = if zone == Zone::Logo {
        vec![
            LightingEffect::Static,
            LightingEffect::Breathe,
            LightingEffect::Cycle,
            LightingEffect::Disabled,
        ]
    } else {
        vec![
            LightingEffect::Static,
            LightingEffect::Breathe,
            LightingEffect::Cycle,
            LightingEffect::Wave,
            LightingEffect::Ripple,
            LightingEffect::Disabled,
            LightingEffect::Onboard,
        ]
    };
    let active = if zone == Zone::Logo {
        lighting
            .zones
            .logo
            .as_ref()
            .and_then(|logo| logo.effect)
            .unwrap_or(effect)
    } else {
        effect
    };
    let pal = theme::palette(cx);
    PanelCard::new(
        tr!("lighting.effect"),
        Icon::new(IconName::Palette),
        v_flex()
            .gap_0p5()
            .children(choices.into_iter().map(|choice| {
                let selected = active == choice;
                let description = match choice {
                    LightingEffect::Disabled => Some(tr!("lighting.effect_off_description")),
                    LightingEffect::Onboard => Some(tr!("lighting.effect_onboard_description")),
                    LightingEffect::Ripple => Some(tr!("lighting.effect_ripple_description")),
                    _ => None,
                };
                MenuRow::new(("g915-effect", u32::from(effect_index(choice))))
                    .selected(selected)
                    .on_click(move |_, _, cx| choose_effect(zone, choice, cx))
                    .child(v_flex().child(effect_label(choice)).children(
                        description.map(|text| {
                            div().text_caption().text_color(pal.text_muted).child(text)
                        }),
                    ))
            })),
    )
}

fn choose_effect(zone: Zone, effect: LightingEffect, cx: &mut App) {
    edit_lighting(cx, move |lighting| {
        if zone == Zone::Logo {
            let logo = lighting
                .zones
                .logo
                .get_or_insert_with(LightingZone::default);
            logo.effect = Some(effect);
            return;
        }
        match effect {
            LightingEffect::Onboard => {
                lighting.effect = LightingEffect::Onboard;
                lighting.enabled = false;
            }
            LightingEffect::Disabled => {
                lighting.effect = LightingEffect::Disabled;
                lighting.enabled = true;
            }
            other => {
                lighting.effect = other;
                lighting.enabled = true;
            }
        }
    });
}

fn transition_row(ramp: u8, _cx: &App) -> impl IntoElement {
    let options = [
        (0_u8, tr!("lighting.transition_default")),
        (1, tr!("lighting.transition_smooth")),
        (2, tr!("lighting.transition_instant")),
    ];
    v_flex()
        .gap_1()
        .child(div().text_body().child(tr!("lighting.transition")))
        .child(
            h_flex()
                .gap_1()
                .children(options.into_iter().map(|(value, label)| {
                    Pill::new(("g915-ramp", u32::from(value)), label)
                        .selected(ramp == value)
                        .on_click(move |_, _, cx| {
                            edit_lighting(cx, move |lighting| lighting.effect_ramp = value);
                        })
                })),
        )
}

fn effect_index(effect: LightingEffect) -> u8 {
    match effect {
        LightingEffect::Static => 0,
        LightingEffect::Onboard => 1,
        LightingEffect::Disabled => 2,
        LightingEffect::Breathe => 3,
        LightingEffect::Cycle => 4,
        LightingEffect::Wave => 5,
        LightingEffect::Ripple => 6,
    }
}

fn keyboard_read_failed(cx: &App) -> bool {
    let Some(state) = AppState::try_read(cx) else {
        return false;
    };
    let Some(key) = state.current_persistent_key() else {
        return false;
    };
    state
        .keyboard_lighting(key)
        .is_some_and(|cache| cache.read_error.is_some())
}

fn keyboard_reading(cx: &App) -> Option<openlogi_ipc::KeyboardLightingReading> {
    let state = AppState::try_read(cx)?;
    let key = state.current_persistent_key()?;
    state.keyboard_lighting(key)?.reading
}

fn mode_button(
    id: &'static str,
    label: gpui::SharedString,
    selected: bool,
    drag: bool,
    cx: &mut Context<G915Panel>,
) -> Button {
    Button::new(id)
        .label(label)
        .selected(selected)
        .selected_segment(selected, cx)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.drag = drag;
            this.anchor = None;
            cx.notify();
        }))
}

fn chip_button(
    kind: BoardKind,
    chip: Chip,
    label: gpui::SharedString,
    panel: Entity<G915Panel>,
) -> impl IntoElement {
    Pill::new(("g915-chip", chip as u32), label).on_click(move |_, _, cx| {
        panel.update(cx, |this, cx| {
            this.selected = board::chip_ids(chip, kind).into_iter().collect();
            cx.notify();
        });
    })
}

fn swatch_button(
    color: Rgb,
    selected: bool,
    pal: Palette,
    panel: Entity<G915Panel>,
) -> impl IntoElement {
    div()
        .size(px(24.))
        .rounded(pal.control_radius)
        .bg(rgb(color.packed()))
        .border_1()
        .border_color(if selected {
            theme::accent()
        } else {
            pal.border
        })
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            panel.update(cx, |this, cx| {
                this.brush = color;
                this.paint_selection(cx);
            });
        })
}

fn configured_timeouts(cx: &App) -> (Option<u16>, Option<u16>) {
    AppState::try_read(cx).map_or((None, None), AppState::power_timeouts)
}

fn resolved_timeouts(cx: &App) -> (u16, u16) {
    let (idle, sleep) = configured_timeouts(cx);
    let reading = keyboard_reading(cx);
    (
        idle.or_else(|| reading.map(|reading| reading.idle_s))
            .unwrap_or(60),
        sleep
            .or_else(|| reading.map(|reading| reading.sleep_s))
            .unwrap_or(300),
    )
}

fn power_card(
    idle: Option<u16>,
    sleep: Option<u16>,
    pal: Palette,
    cx: &mut Context<G915Panel>,
) -> impl IntoElement {
    let (shown_idle, shown_sleep) = resolved_timeouts(cx);
    let idle_value = idle.unwrap_or(shown_idle);
    let sleep_value = sleep.unwrap_or(shown_sleep);
    PanelCard::new(
        tr!("lighting.power_saving"),
        Icon::new(IconName::Sun),
        v_flex()
            .gap_3()
            .child(div().text_body().child(tr!("lighting.dim_after")))
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!("lighting.dim_after_description")),
            )
            .child(timeout_pills(
                "dim",
                &[15, 30, 60, 120, 300, 600],
                idle_value,
                true,
                shown_sleep,
                cx,
            ))
            .child(div().text_body().child(tr!("lighting.turn_off_after")))
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!("lighting.turn_off_after_description")),
            )
            .child(timeout_pills(
                "off",
                &[60, 300, 600, 900, 1800, 3600],
                sleep_value,
                false,
                shown_idle,
                cx,
            ))
            .when(!power_timeouts_ordered(shown_idle, shown_sleep), |column| {
                column.child(
                    div()
                        .text_color(pal.text_danger)
                        .text_caption()
                        .child(tr!("lighting.sleep_order")),
                )
            })
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(keyboard_setting_line(cx)),
            )
            .child(
                Button::new("g915-use-keyboard")
                    .label(tr!("lighting.use_keyboard_setting"))
                    .on_click(|_, _, cx| {
                        AppState::apply(cx, |state| state.commit_power_timeouts(None, None));
                    }),
            ),
    )
}

fn timeout_pills(
    prefix: &'static str,
    steps: &[u16],
    current: u16,
    dim: bool,
    other: u16,
    _cx: &mut Context<G915Panel>,
) -> impl IntoElement {
    let mut pills: Vec<_> = steps
        .iter()
        .copied()
        .map(|seconds| (seconds, time_label(seconds)))
        .collect();
    pills.push((TIMEOUT_NEVER, tr!("lighting.never")));
    h_flex()
        .gap_1()
        .flex_wrap()
        .children(pills.into_iter().map(|(seconds, label)| {
            let allowed = if dim {
                other == TIMEOUT_NEVER || (seconds != TIMEOUT_NEVER && seconds <= other)
            } else {
                power_timeouts_ordered(other, seconds)
            };
            Pill::new((prefix, u32::from(seconds)), label)
                .selected(current == seconds)
                .disabled(!allowed)
                .on_click(move |_, _, cx| {
                    if !allowed {
                        return;
                    }
                    let (idle, sleep) = configured_timeouts(cx);
                    if dim {
                        AppState::apply(cx, |state| {
                            state.commit_power_timeouts(Some(seconds), sleep)
                        });
                    } else {
                        AppState::apply(cx, |state| {
                            state.commit_power_timeouts(idle, Some(seconds))
                        });
                    }
                })
        }))
}

fn time_label(seconds: u16) -> gpui::SharedString {
    if seconds == TIMEOUT_NEVER {
        return tr!("lighting.never");
    }
    if seconds.is_multiple_of(3600) {
        return tr!("device.backlight_duration_hours", hours => seconds / 3600);
    }
    if seconds.is_multiple_of(60) {
        return tr!("device.backlight_duration_minutes", minutes => seconds / 60);
    }
    tr!("device.backlight_duration_seconds", seconds => seconds)
}

fn keyboard_setting_line(cx: &App) -> String {
    let Some(reading) = keyboard_reading(cx) else {
        return tr!("lighting.reading").to_string();
    };
    format!(
        "{}: {} {}, {} {}",
        tr!("lighting.keyboard_setting"),
        tr!("lighting.dim_after"),
        time_label(reading.idle_s),
        tr!("lighting.turn_off_after"),
        time_label(reading.sleep_s),
    )
}

fn what_happens(
    kind: BoardKind,
    idle: Option<u16>,
    sleep: Option<u16>,
    pal: Palette,
    cx: &App,
) -> impl IntoElement {
    let idle_s = idle.unwrap_or_else(|| resolved_timeouts(cx).0);
    let sleep_s = sleep.unwrap_or_else(|| resolved_timeouts(cx).1);
    let lighting = AppState::try_read(cx).map_or_else(Lighting::default, AppState::lighting);
    PanelCard::new(
        tr!("lighting.power_what"),
        Icon::new(IconName::Info),
        v_flex().gap_2()
            .child(h_flex().gap_2().items_center().child(mini_board(kind, &lighting, pal, 100)).child(
                v_flex()
                    .child(div().text_body().child(tr!("lighting.power_typing")))
                    .child(div().text_caption().text_color(pal.text_muted).child(tr!("lighting.power_typing_hint"))),
            ))
            .child(h_flex().gap_2().items_center().child(mini_board(kind, &lighting, pal, 50)).child(
                v_flex()
                    .child(div().text_body().child(tr!("lighting.power_after_dim", time => time_label(idle_s).to_string())))
                    .child(div().text_caption().text_color(pal.text_muted).child(tr!("lighting.power_dim_hint"))),
            ))
            .child(h_flex().gap_2().items_center().child(mini_board(kind, &lighting, pal, 0)).child(
                v_flex()
                    .child(div().text_body().child(tr!("lighting.power_after_off", time => time_label(sleep_s).to_string())))
                    .child(div().text_caption().text_color(pal.text_muted).child(tr!("lighting.power_off_hint"))),
            ))
            .child(div().text_caption().text_color(pal.text_muted).child(tr!("lighting.power_onboard_note"))),
    )
}

fn mini_board(
    kind: BoardKind,
    lighting: &Lighting,
    pal: Palette,
    dim_percent: u8,
) -> impl IntoElement {
    let unit = board::unit_px(kind, PageScale::Power);
    let preview = if dim_percent == 0 {
        let mut off = lighting.clone();
        off.effect = LightingEffect::Disabled;
        off.enabled = true;
        off
    } else {
        let mut lit = lighting.clone();
        lit.brightness = u8::try_from(u16::from(lit.brightness) * u16::from(dim_percent) / 100)
            .unwrap_or(lit.brightness);
        lit
    };
    div()
        .relative()
        .w(px(board::width(kind) * unit))
        .h(px(board::height() * unit))
        .children(board::shapes(kind).into_iter().map(move |shape| {
            let color = paint_of(&shape, &preview, Zone::Keys, false);
            div()
                .absolute()
                .left(px(shape.x * unit))
                .top(px(shape.y * unit))
                .w(px((shape.w * unit - 1.).max(1.)))
                .h(px((shape.h * unit - 1.).max(1.)))
                .rounded(if shape.round {
                    px(shape.w * unit)
                } else {
                    px(1.)
                })
                .bg(rgb(color.packed()))
                .border_1()
                .border_color(pal.border)
        }))
}

struct Face<'a> {
    lighting: &'a Lighting,
    zone: Zone,
    selected: &'a BTreeSet<u16>,
    per_key: bool,
    pal: Palette,
}

fn draw_board(
    kind: BoardKind,
    scale: PageScale,
    face: &Face<'_>,
    cx: &mut Context<G915Panel>,
) -> impl IntoElement {
    let unit = board::unit_px(kind, scale);
    div()
        .relative()
        .w(px(board::width(kind) * unit))
        .h(px(board::height() * unit))
        .children(
            board::shapes(kind)
                .into_iter()
                .map(|shape| key_face(shape, unit, face, cx)),
        )
}

fn key_face(shape: Shape, unit: f32, face: &Face<'_>, cx: &mut Context<G915Panel>) -> gpui::Div {
    let color = paint_of(&shape, face.lighting, face.zone, face.per_key);
    let marked = shape.id.is_some_and(|id| face.selected.contains(&id));
    let selectable = face.per_key && shape.id.is_some();
    div()
        .absolute()
        .left(px(shape.x * unit))
        .top(px(shape.y * unit))
        .w(px(shape.w * unit - 2.))
        .h(px(shape.h * unit - 2.))
        .rounded(if shape.round {
            px(shape.w * unit)
        } else {
            face.pal.control_radius
        })
        .overflow_hidden()
        .bg(rgb(color.packed()))
        .border_1()
        .border_color(if marked {
            theme::accent()
        } else {
            face.pal.border
        })
        .when(selectable, |key| {
            let id = shape.id.unwrap_or(0);
            key.cursor_pointer().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.on_key(id, cx)),
            )
        })
        .when(unit >= 20. && !shape.label.is_empty(), |key| {
            key.flex()
                .items_center()
                .justify_center()
                .text_xs()
                .child(shape.label)
        })
}

fn paint_of(shape: &Shape, lighting: &Lighting, zone: Zone, per_key: bool) -> Rgb {
    if per_key {
        if let Some(id) = shape.id
            && let Some(color) = lighting
                .per_key
                .as_ref()
                .and_then(|per_key| per_key.keys.get(&id))
        {
            return *color;
        }
        let base = lighting
            .per_key
            .as_ref()
            .map_or(PerKeyBase::Static, |per_key| per_key.base);
        if base == PerKeyBase::Off {
            return Rgb::new(0x3a, 0x3a, 0x3e);
        }
        return lighting
            .per_key
            .as_ref()
            .map_or(lighting.color, |per_key| per_key.base_color);
    }
    if !lighting.enabled
        || matches!(
            lighting.effect,
            LightingEffect::Onboard | LightingEffect::Disabled
        )
    {
        return Rgb::new(0x2c, 0x2c, 0x30);
    }
    let effect = if zone == Zone::Logo {
        lighting
            .zones
            .logo
            .as_ref()
            .and_then(|logo| logo.effect)
            .unwrap_or(lighting.effect)
    } else {
        lighting.effect
    };
    let color = match effect {
        LightingEffect::Wave | LightingEffect::Ripple => {
            wave_color(shape.x, lighting.effect_saturation)
        }
        LightingEffect::Cycle => wave_color(4., lighting.effect_saturation),
        _ => lighting.color,
    };
    scale_brightness(color, lighting.brightness)
}

fn wave_color(x: f32, saturation: u8) -> Rgb {
    // One still frame of Direction 1 across a full-size board: violet at the
    // left, through magenta and red, orange at the right. The other way
    // around the wheel puts a green band through the numpad.
    let span = board::width(board::BoardKind::Full);
    let hue = (280. + (x / span) * 110.).rem_euclid(360.);
    let chroma = f32::from(saturation) / 255.;
    let sector = hue / 60.;
    let x_part = chroma * (1. - (sector.rem_euclid(2.) - 1.).abs());
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "hue sector is 0..=5"
    )]
    let sector = sector as u8;
    let (red, green, blue) = match sector {
        0 => (chroma, x_part, 0.),
        1 => (x_part, chroma, 0.),
        2 => (0., chroma, x_part),
        3 => (0., x_part, chroma),
        4 => (x_part, 0., chroma),
        _ => (chroma, 0., x_part),
    };
    let match_white = 1. - chroma;
    Rgb::new(
        channel(red + match_white),
        channel(green + match_white),
        channel(blue + match_white),
    )
}

fn channel(value: f32) -> u8 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped"
    )]
    {
        (value.clamp(0., 1.) * 255.).round() as u8
    }
}

fn scale_brightness(color: Rgb, brightness: u8) -> Rgb {
    let scale = |component: u8| {
        u8::try_from(u16::from(component) * u16::from(brightness) / 100).unwrap_or(component)
    };
    let (r, g, b) = color.components();
    Rgb::new(scale(r), scale(g), scale(b))
}

#[cfg(test)]
mod tests {
    use super::wave_color;

    #[test]
    fn wave_runs_violet_to_orange() {
        let (left_r, left_g, left_b) = wave_color(0., 255).components();
        let right = board_right();
        let (right_r, right_g, right_b) = right.components();
        assert!(left_b > left_r && left_b > left_g);
        assert!(right_r > right_g && right_g > right_b);
    }

    fn board_right() -> openlogi_core::color::Rgb {
        wave_color(super::board::width(super::board::BoardKind::Full), 255)
    }
}
