use super::*;

#[cfg(test)]
mod banner_tests {
    use super::banner_cover_uv;

    #[test]
    fn wider_banner_crops_sides_symmetrically() {
        // Typical 2560x1066 (2.4:1) YouTube Music artist banner in a 1.6:1 hero box.
        let uv = banner_cover_uv(2.4, 1.6);
        assert!((uv.width() - (1.6 / 2.4)).abs() < 1e-5);
        assert!((uv.height() - 1.0).abs() < 1e-5);
        assert!((uv.left() - (1.0 - uv.right())).abs() < 1e-5);
    }

    #[test]
    fn taller_banner_crops_bottom_keeping_top() {
        let uv = banner_cover_uv(1.5, 2.0);
        assert!((uv.width() - 1.0).abs() < 1e-5);
        assert!((uv.top() - 0.0).abs() < 1e-5);
        assert!((uv.height() - 0.75).abs() < 1e-5);
    }
}

