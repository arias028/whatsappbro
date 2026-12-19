use super::*;

use super::*;

/// Timers count in Inter's tabular figures whatever face draws the
/// rest, and fall back like the interface text of their weight.
#[test]
fn timers_count_in_figures_of_one_width() {
    use fastframe_fonts::Weight;
    let mut fonts = fastframe_fonts::FontSetup::default().definitions();
    add_tabular(&mut fonts);
    for weight in Weight::ALL {
        let family = &fonts.families[&tabular_family(weight)];
        assert_eq!(family[0], format!("whatsappbro-tabular-{}", weight.name()));
        assert_eq!(family[1..], fonts.families[&weight.family()][..]);
    }
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts);
    let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
    output.textures_delta.clear();
    let widths: Vec<f32> = ["0:00", "1:11", "8:48"]
        .into_iter()
        .map(|time| {
            ctx.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(
                        time.into(),
                        tabular(Weight::Medium, 14.0),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .x
            })
        })
        .collect();
    ctx.tex_manager().write().take_delta().clear();
    assert!(
        widths.iter().all(|width| (width - widths[0]).abs() < 0.01),
        "{widths:?}"
    );
}

#[test]
fn raised_surfaces_get_a_lit_edge_and_a_denser_shadow() {
    let preset = |name: &str| {
        crate::theme::presets()
            .find(|theme| theme.filename == name)
            .unwrap()
            .palette
    };
    // A mid-dark custom palette follows too.
    let mut mid = Palette::dark();
    mid.chat = Color32::from_rgb(0x3a, 0x3f, 0x4b);
    mid.bubble_in = Color32::from_rgb(0x4c, 0x52, 0x60);
    let palettes = [
        Palette::dark(),
        preset("Catppuccin.json"),
        mid,
        Palette::light(),
        preset("Catppuccin Latte.json"),
    ];
    let luminance = |color: Color32| contrast(color, Color32::BLACK);
    for palette in palettes {
        for fill in [palette.bubble_in, palette.bubble_out, palette.panel] {
            let edge = palette.raised_edge(fill);
            // Lighter than the surface, or the same where it is white.
            assert!(
                luminance(edge) > luminance(fill) || fill == Color32::WHITE,
                "{fill:?} -> {edge:?}"
            );
            if palette.dark {
                // Close to a bubble: a hint, not an outline.
                if fill != palette.panel {
                    let lift = contrast(edge, palette.chat) / contrast(fill, palette.chat);
                    assert!(lift > 1.05 && lift < 1.6, "{fill:?} -> {edge:?}: {lift}");
                }
            } else {
                // Toward white, never toward the dark text.
                assert_eq!(edge, fill.lerp_to_gamma(Color32::WHITE, LIGHT_EDGE_TINT));
            }
        }
        // The same lift in every theme, as heavy as the light theme's.
        let shadow = palette.bubble_shadow();
        assert_eq!((shadow.offset, shadow.blur), ([0, 2], 6));
        assert_eq!(
            shadow.color,
            Palette::light().bubble_shadow().color,
            "{:?}",
            palette.shadow
        );
    }
}

/// The palette decides the theme, and the desktop's rendering its text
/// options: linear coverage in both themes on Linux, as GTK draws it.
#[test]
fn text_follows_the_desktop_rendering_in_both_themes() {
    let rendering = text_rendering();
    for palette in [Palette::dark(), Palette::light()] {
        let ctx = egui::Context::default();
        apply(&ctx, &palette);
        let options = ctx.global_style().visuals.text_options;
        assert_eq!(
            options.color_transfer_function,
            rendering.color_transfer_function(palette.dark),
            "dark: {}",
            palette.dark
        );
        assert_eq!(options.subpixel_binning, rendering.subpixel_positioning);
        #[cfg(target_os = "linux")]
        assert_eq!(
            options.color_transfer_function,
            egui::epaint::FontColorTransferFunction::Off
        );
    }
}

fn assert_readable(name: &str, pairs: &[(&str, Color32, Color32)], target: f32) {
    for (what, color, background) in pairs {
        let ratio = contrast(*color, *background);
        assert!(
            ratio >= target,
            "{name}: {what} is {ratio:.2}:1, needs {target}:1"
        );
    }
}

/// Secondary and dim carry real content: previews, times, numbers,
/// hints. They must reach WCAG AA wherever the built-in themes put them.
#[test]
fn built_in_text_colours_reach_aa() {
    for (name, p) in [
        ("dark", Palette::dark()),
        ("light", Palette::light()),
        ("messages", Palette::messages()),
        ("messages light", Palette::messages_light()),
    ] {
        let mut pairs = Vec::new();
        for (surface, background) in [
            ("window", p.window),
            ("panel", p.panel),
            ("surface", p.surface),
            ("menu", p.overlay),
        ] {
            pairs.push((
                "secondary on ".to_owned() + surface,
                p.secondary,
                background,
            ));
            pairs.push(("dim on ".to_owned() + surface, p.dim, background));
        }
        // The Messages palettes take the Mac's system blue as their
        // accent, with white labels on it, exactly as macOS draws its
        // own controls; Apple accepts under 4.5:1 there, so they are
        // checked against Apple's colours in `messages_accent_is_apples`
        // instead. Their text colours above still reach AA.
        if p.bubbles != BubbleStyle::Messages {
            pairs.push(("accent text on panel".into(), p.accent, p.panel));
            pairs.push(("button label on accent".into(), p.on_accent, p.accent));
        }
        let pairs: Vec<_> = pairs
            .iter()
            .map(|(what, color, background)| (what.as_str(), *color, *background))
            .collect();
        assert_readable(name, &pairs, 4.5);
    }
    let light = Palette::light();
    assert_readable(
        "light",
        &[
            ("secondary on chat", light.secondary, light.chat),
            ("dim on chat", light.dim, light.chat),
        ],
        4.5,
    );
}

/// Links in others' Messages bubbles reach WCAG AA, as does their
/// secondary text.
#[test]
fn links_read_on_messages_bubbles() {
    for palette in [Palette::messages(), Palette::messages_light()] {
        let fill = palette.bubble_in;
        let inside = palette.on_bubble(false);
        for (what, color) in [("link", inside.link), ("secondary", inside.secondary)] {
            let ratio = contrast(color, fill);
            assert!(ratio >= 4.5, "dark {}, {what}: {ratio:.2}:1", palette.dark);
        }
    }
}

/// The Messages palettes' accent is the Mac's system blue
/// (`NSColor.systemBlue`, macOS 27: `#0088FF` in Aqua, `#0091FF` in
/// Dark Aqua), with white on it, as macOS draws its controls.
#[test]
fn messages_accent_is_apples() {
    let light = Palette::messages_light();
    assert_eq!(light.accent, Color32::from_rgb(0x00, 0x88, 0xff));
    assert_eq!(light.on_accent, Color32::WHITE);
    let dark = Palette::messages();
    assert_eq!(dark.accent, Color32::from_rgb(0x00, 0x91, 0xff));
    assert_eq!(dark.on_accent, Color32::WHITE);
}

/// Your own Messages bubbles follow a default Mac exactly rather than
/// WCAG: iMessage blue with white text, links and ticks on it, which
/// Apple accepts at under 4.5:1 (about 1.9:1 at the light gradient's
/// cyan top). Their colours are Apple's, and everything on them is
/// white, the most any colour reaches on that blue.
#[test]
fn own_messages_bubbles_follow_apple() {
    for (palette, blue) in [
        (Palette::messages(), MESSAGES_BLUE_DARK),
        (Palette::messages_light(), MESSAGES_BLUE_LIGHT),
    ] {
        assert_eq!(palette.bubble_out_gradient(), Some((blue[0], blue[1])));
        let inside = palette.on_bubble(true);
        let white = |c: Color32| {
            contrast(c, palette.bubble_out)
                >= contrast(Color32::WHITE, palette.bubble_out) * 0.9
        };
        assert!(white(inside.text), "dark {}: text", palette.dark);
        assert!(white(inside.link), "dark {}: link", palette.dark);
        assert_eq!(inside.accent, Color32::WHITE);
    }
}

/// The bubble style never comes from a stored palette, so a cached or
/// edited one cannot turn a custom theme into the Messages style.
#[test]
fn stored_palettes_keep_whatsapp_bubbles() {
    let mut stored = serde_json::to_value(Palette::messages()).unwrap();
    stored["bubbles"] = "messages".into();
    let palette: Palette = serde_json::from_value(stored).unwrap();
    assert_eq!(palette.bubbles, BubbleStyle::WhatsApp);
}

/// Bubble contents stay readable for every palette, custom ones included.
#[test]
fn bubble_text_is_readable_in_every_palette() {
    let palettes = [
        ("dark", Palette::dark()),
        ("light", Palette::light()),
        ("messages", Palette::messages()),
        ("messages light", Palette::messages_light()),
    ]
    .into_iter()
    .map(|(name, palette)| (name.to_owned(), palette))
    .chain(presets().map(|theme| (theme.filename.clone(), theme.palette)));
    for (name, palette) in palettes {
        for own in [false, true] {
            // Your own Messages bubbles are Apple's white on iMessage
            // blue: see `own_messages_bubbles_follow_apple`.
            if own && palette.bubbles == BubbleStyle::Messages {
                continue;
            }
            let fill = if own {
                palette.bubble_out
            } else {
                palette.bubble_in
            };
            let bubble = palette.on_bubble(own);
            let name = format!("{name}, {} bubble", if own { "own" } else { "their" });
            assert_readable(
                &name,
                &[
                    ("text", bubble.text, fill),
                    ("secondary", bubble.secondary, fill),
                    ("dim", bubble.dim, fill),
                ],
                4.5,
            );
            assert_readable(&name, &[("read ticks", bubble.read, fill)], 3.0);
        }
    }
}

/// WCAG contrast ratio between two opaque colours.
fn contrast(a: Color32, b: Color32) -> f32 {
    let luminance = |color: Color32| {
        let linear = egui::Rgba::from(color);
        0.2126 * linear.r() + 0.7152 * linear.g() + 0.0722 * linear.b()
    };
    let (light, dark) = {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b), a.min(b))
    };
    (light + 0.05) / (dark + 0.05)
}

#[test]
fn spotifast_palettes_also_colour_the_conversation() {
    let themes: Vec<_> = presets().collect();
    assert_eq!(themes.len(), 8);
    for theme in themes {
        let palette = theme.palette;
        assert_eq!(palette.chat, palette.window);
        assert_eq!(
            palette.bubble_in,
            palette.surface.lerp_to_gamma(palette.text, 0.05)
        );
        assert_ne!(palette.bubble_out, palette.bubble_in);
        assert_eq!(palette.link, palette.accent);
        // Bubbles stand out from the chat more than surfaces do, and
        // their text stays readable.
        let name = &theme.filename;
        assert!(
            contrast(palette.bubble_in, palette.chat) > contrast(palette.surface, palette.chat),
            "{name}: incoming bubbles stand out"
        );
        assert!(
            contrast(palette.bubble_out, palette.chat) > 1.35,
            "{name}: outgoing bubbles stand out"
        );
        for bubble in [palette.bubble_in, palette.bubble_out] {
            assert!(
                contrast(palette.text, bubble) >= 4.5,
                "{name}: text on {bubble:?} is readable"
            );
        }
        assert_eq!(
            palette.dark,
            !matches!(
                theme.filename.as_str(),
                "Catppuccin Latte.json" | "Rose Pine Dawn.json"
            )
        );
    }
}

#[test]
fn rose_pine_dawn_hovered_primary_buttons_keep_readable_content() {
    let palette = presets()
        .find(|theme| theme.filename == "Rose Pine Dawn.json")
        .unwrap()
        .palette;
    let ratio = contrast(palette.on_accent, palette.accent_hover);
    assert!(ratio >= 4.5, "hover contrast is only {ratio:.2}:1");
}

/// Every colour WhatsappBro has can be set by name, including the chat
/// colours Spotifast's palettes lack; explicit ones win over derived ones.
#[test]
fn palette_files_set_every_colour_and_keep_explicit_chat_colours() {
    let palette: Palette = fastframe_theme::parse_palette(
        r##"{"base":"light","colors":{"window":"#101010","accent":"#203040","chat":"#010203","bubble_out":"#040506","shadow":"#00000080"}}"##,
    )
    .unwrap();
    assert!(!palette.dark);
    assert_eq!(palette.chat, Color32::from_rgb(1, 2, 3));
    assert_eq!(palette.bubble_out, Color32::from_rgb(4, 5, 6));
    assert_eq!(palette.link, Color32::from_rgb(0x20, 0x30, 0x40));
    assert_eq!(palette.shadow, Color32::from_black_alpha(128));
    assert_eq!(palette.panel, Palette::light().panel);
    for name in [
        "window",
        "panel",
        "surface",
        "surface_hover",
        "surface_active",
        "outline",
        "text",
        "secondary",
        "dim",
        "accent",
        "accent_hover",
        "on_accent",
        "danger",
        "warning",
        "overlay",
        "shadow",
        "chat",
        "bubble_in",
        "bubble_out",
        "link",
        "read",
    ] {
        let mut palette = Palette::dark();
        assert!(
            fastframe_theme::Palette::set(&mut palette, name, Color32::RED),
            "{name}"
        );
    }
    assert!(
        fastframe_theme::parse_palette::<Palette>(r##"{"colors":{"typo":"#ffffff"}}"##)
            .is_err()
    );
}

/// WhatsappBro's Omarchy template adds the chat colours to the base ones and
/// renders as Omarchy's own renderer does.
#[test]
fn the_omarchy_template_renders_like_omarchy_in_light_and_dark_themes() {
    const TEMPLATE: &str = include_str!("../../contrib/omarchy/whatsappbro.json.tpl");
    for (colors, expected) in [
        (
            include_str!("../../tests/fixtures/omarchy/catppuccin.tsv"),
            include_str!("../../tests/fixtures/omarchy/catppuccin.json"),
        ),
        (
            include_str!("../../tests/fixtures/omarchy/catppuccin-latte.tsv"),
            include_str!("../../tests/fixtures/omarchy/catppuccin-latte.json"),
        ),
    ] {
        let actual =
            fastframe_theme::omarchy::render_seed::<Palette>(TEMPLATE, colors).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
            serde_json::from_str::<serde_json::Value>(expected).unwrap()
        );
    }
    assert_eq!(DESKTOP_THEMES.omarchy_template, TEMPLATE);
    // A copy of the current template is never taken for an outdated one.
    assert!(
        !DESKTOP_THEMES
            .omarchy_previous_templates
            .contains(&TEMPLATE)
    );
}

/// The hook packages install must be the one fastframe-theme describes.
/// A Windows checkout may turn its line endings into CRLF.
#[test]
fn the_shipped_omarchy_hook_has_not_drifted() {
    assert_eq!(
        include_str!("../../contrib/omarchy/whatsappbro-theme").replace("\r\n", "\n"),
        fastframe_theme::omarchy::hook_script("whatsappbro")
    );
}

#[test]
fn readable_on_leaves_a_readable_colour_alone() {
    let light = Palette::light();
    assert_eq!(
        readable_on(light.bubble_in, light.secondary, light.text, 4.5),
        light.secondary
    );
}

#[test]
fn hsl_hits_the_primaries() {
    assert_eq!(hsl(0.0, 1.0, 0.5), Color32::from_rgb(255, 0, 0));
    assert_eq!(hsl(120.0, 1.0, 0.5), Color32::from_rgb(0, 255, 0));
    assert_eq!(hsl(240.0, 1.0, 0.5), Color32::from_rgb(0, 0, 255));
}
