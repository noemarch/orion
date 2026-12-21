//! The shell's asset source: the default component bundle plus the Lucide
//! glyphs it does not embed.

// The default component bundle embeds only 101 icons; these Lucide glyphs are
// outside it, so register just the extras the shell uses and fall back to it.
gpui_kit::assets::icon_assets!(
    ShellIcons,
    [
        X,
        Pencil,
        Columns2,
        ZoomIn,
        MessageCircle,
        GitCompare,
        CircleQuestionMark
    ]
);

pub(super) struct ShellAssets;

impl gpui_kit::AssetSource for ShellAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some(bytes) = ShellIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ShellIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
