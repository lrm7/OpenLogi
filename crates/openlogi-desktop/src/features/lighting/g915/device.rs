//! Device-tab cards that belong to the G915 X lighting work: the board
//! choice, and the two illustrative rows. Neither writes the keyboard.

use gpui::{
    App, IntoElement, ParentElement, SharedString, Styled, div, prelude::FluentBuilder as _,
};
use gpui_kit::component::{
    Disableable as _, Icon, IconName, Selectable as _,
    button::{Button, ButtonGroup},
    v_flex,
};
use openlogi_core::config::{KeyboardFormat, KeyboardLayoutSetting, LayoutResolution};

use super::current_board;
use crate::state::AppState;
use crate::ui::components::PanelCard;
use crate::ui::theme::{Palette, SelectableStyle as _, Typography as _};

/// Layout, onboard-memory and disabled-keys cards for a G915 X.
pub(crate) fn device_cards(pal: Palette, cx: &App) -> impl IntoElement {
    v_flex()
        .w_full()
        .gap_3()
        .child(onboard_card(pal))
        .child(disabled_keys_card(pal))
        .child(layout_card(pal, cx))
}

fn onboard_card(pal: Palette) -> impl IntoElement {
    PanelCard::new(
        tr!("lighting.onboard_memory"),
        Icon::new(IconName::Folder),
        v_flex()
            .gap_2()
            .child(tag(tr!("lighting.illustrative"), pal))
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!("lighting.onboard_active")),
            )
            .child(
                ButtonGroup::new("g915-profiles")
                    .child(
                        Button::new("g915-profile-current")
                            .label(tr!("lighting.onboard_current"))
                            .selected(true),
                    )
                    .child(
                        Button::new("g915-profile-other")
                            .disabled(true)
                            .label(tr!("lighting.onboard_other")),
                    ),
            )
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!("lighting.onboard_note")),
            ),
    )
}

fn disabled_keys_card(pal: Palette) -> impl IntoElement {
    PanelCard::new(
        tr!("lighting.disabled_keys_title"),
        Icon::new(IconName::Info),
        v_flex()
            .gap_2()
            .child(tag(tr!("lighting.illustrative"), pal))
            .child(div().text_body().child(tr!("lighting.disabled_keys_row")))
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!("lighting.disabled_keys_description")),
            ),
    )
}

fn layout_card(pal: Palette, cx: &App) -> impl IntoElement {
    let (_, resolution) = current_board(cx);
    let setting =
        AppState::try_read(cx).map_or(KeyboardLayoutSetting::Auto, AppState::keyboard_layout);
    PanelCard::new(
        tr!("lighting.keyboard_layout"),
        Icon::new(IconName::Settings),
        v_flex()
            .gap_2()
            .child(div().text_body().child(tr!("lighting.layout")))
            .child(
                div()
                    .text_caption()
                    .text_color(pal.text_muted)
                    .child(tr!("lighting.layout_description")),
            )
            .child(layout_group(setting, cx))
            .child(layout_status(resolution, pal, cx)),
    )
}

fn layout_group(setting: KeyboardLayoutSetting, cx: &App) -> impl IntoElement {
    let choices = [
        (KeyboardLayoutSetting::Auto, tr!("lighting.layout_auto")),
        (KeyboardLayoutSetting::Tkl, tr!("lighting.layout_tkl")),
        (KeyboardLayoutSetting::Full, tr!("lighting.layout_full")),
    ];
    ButtonGroup::new("g915-layout")
        .w_full()
        .children(
            choices
                .into_iter()
                .enumerate()
                .map(|(index, (value, label))| {
                    let selected = setting == value;
                    Button::new(("g915-layout", index))
                        .flex_1()
                        .label(label)
                        .selected(selected)
                        .selected_segment(selected, cx)
                }),
        )
        .on_click(|indices, _, cx| {
            let value = match indices.first().copied() {
                Some(1) => KeyboardLayoutSetting::Tkl,
                Some(2) => KeyboardLayoutSetting::Full,
                _ => KeyboardLayoutSetting::Auto,
            };
            AppState::apply(cx, |state| state.commit_keyboard_layout(value));
        })
}

fn layout_status(resolution: LayoutResolution, pal: Palette, _cx: &App) -> impl IntoElement {
    let manual = matches!(resolution, LayoutResolution::Manual { .. });
    let text = match resolution {
        LayoutResolution::Recognized(format) => {
            tr!("lighting.layout_detected", format => format_name(format))
        }
        LayoutResolution::Manual { auto, .. } => tr!(
            "lighting.layout_manual",
            format => auto.map_or_else(|| tr!("lighting.layout_tkl").to_string(), format_name)
        ),
        LayoutResolution::Unrecognized => tr!("lighting.layout_not_recognized"),
    };
    v_flex()
        .gap_1()
        .child(div().text_caption().text_color(pal.text_muted).child(text))
        .when(manual, |column| {
            column.child(
                Button::new("g915-layout-auto")
                    .label(tr!("lighting.layout_back_to_auto"))
                    .on_click(|_, _, cx| {
                        AppState::apply(cx, |state| {
                            state.commit_keyboard_layout(KeyboardLayoutSetting::Auto)
                        });
                    }),
            )
        })
}

fn format_name(format: KeyboardFormat) -> String {
    match format {
        KeyboardFormat::Tkl => tr!("lighting.layout_tkl").to_string(),
        KeyboardFormat::Full => tr!("lighting.layout_full_name").to_string(),
    }
}

fn tag(text: SharedString, pal: Palette) -> gpui::Div {
    div().text_caption().text_color(pal.text_muted).child(text)
}
