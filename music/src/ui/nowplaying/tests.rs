use super::*;

#[cfg(test)]
mod tests {
    use super::{lyrics_panel_wanted, overwrite};

    /// A frame the texture's size is written into it; another size makes it anew.
    #[test]
    fn a_same_size_frame_overwrites_its_texture() {
        let ctx = egui::Context::default();
        let img = |w, h| egui::ColorImage::filled([w, h], egui::Color32::RED);
        let mut tex = ctx.load_texture("t", img(4, 4), egui::TextureOptions::LINEAR);
        let id = tex.id();
        let pos = |ctx: &egui::Context| {
            let mut delta = ctx.tex_manager().write().take_delta();
            let pos = delta.set.get(&id).and_then(|d| d.last()).map(|d| d.pos);
            delta.clear();
            pos
        };
        pos(&ctx);
        overwrite(&mut tex, img(4, 4));
        assert_eq!(pos(&ctx), Some(Some([0, 0])));
        overwrite(&mut tex, img(8, 8));
        assert_eq!(pos(&ctx), Some(None));
    }

    #[test]
    fn lyrics_panel_holds_state_while_loading_and_tracks_lyrics_availability() {
        // Switching between two songs without lyrics stays centered while loading.
        assert!(!lyrics_panel_wanted(None, false));
        assert!(!lyrics_panel_wanted(Some(false), false));
        // Once lyrics arrive, the panel opens.
        assert!(lyrics_panel_wanted(Some(true), false));
        // Switching away from a song with lyrics keeps the panel open while loading, then closes.
        assert!(lyrics_panel_wanted(None, true));
        assert!(!lyrics_panel_wanted(Some(false), true));
    }
}
