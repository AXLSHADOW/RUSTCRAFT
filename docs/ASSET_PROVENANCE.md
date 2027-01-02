# OUTPOST Launcher — Asset Provenance

All 12 branding assets currently in `assets/outpost/` are **100% original geometric vector artwork** generated specifically for OUTPOST Launcher via a procedural PowerShell `System.Drawing` script (no third-party stock artwork, no AI-generated imagery, and no Minecraft/Mojang/Microsoft motifs).

## Visual Identity Summary

- Dark-slate rounded-square icon frame with an emerald-to-teal accent border.
- Minimalist octagonal beacon shield containing a geometric watchtower spire and emerald aperture diamond.
- Crisp sans-serif `"OUTPOST"` / `"LAUNCHER"` wordmark on `outpost_logo.png`, `outpost_splash.png`, and `source_artwork.jpg` (icon-only on small icons).
- Contains **no** Creeper faces, Minecraft mobs, Nether Portals, block textures, screenshots, or Mojang/Microsoft logos.

## Current Asset Inventory

| Path | Format & Size | Dimensions | Origin / Creation Method | External Dependencies | Redistribution Status |
|---|---|---|---|---|---|
| `assets/outpost/source_artwork.jpg` | JPEG (156,351 B) | 1254×1254 | Procedural `System.Drawing` master | Local Windows font (`Segoe UI`) | Permitted under MIT (see note below) |
| `assets/outpost/outpost_splash.png` | PNG RGBA (167,895 B) | 1024×1024 | Procedural `System.Drawing` master | Local Windows font (`Segoe UI`) | Permitted under MIT |
| `assets/outpost/outpost_logo.png` | PNG RGBA (68,286 B) | 512×512 | Procedural `System.Drawing` master | Local Windows font (`Segoe UI`) | Permitted under MIT |
| `assets/outpost/outpost_icon_256.png` | PNG RGBA (26,957 B) | 256×256 | Procedural icon-only mark | None | Permitted under MIT |
| `assets/outpost/outpost.ico` | Windows ICO (49,500 B) | 16–256 (7 sizes) | Packaged from `icons/icon_*.png` | None | Permitted under MIT |
| `assets/outpost/icons/icon_16.png` | PNG RGBA (810 B) | 16×16 | Procedural icon-only mark | None | Permitted under MIT |
| `assets/outpost/icons/icon_24.png` | PNG RGBA (1,191 B) | 24×24 | Procedural icon-only mark | None | Permitted under MIT |
| `assets/outpost/icons/icon_32.png` | PNG RGBA (1,656 B) | 32×32 | Procedural icon-only mark | None | Permitted under MIT |
| `assets/outpost/icons/icon_48.png` | PNG RGBA (2,562 B) | 48×48 | Procedural icon-only mark | None | Permitted under MIT |
| `assets/outpost/icons/icon_64.png` | PNG RGBA (3,518 B) | 64×64 | Procedural icon-only mark | None | Permitted under MIT |
| `assets/outpost/icons/icon_128.png` | PNG RGBA (12,688 B) | 128×128 | Procedural icon-only mark | None | Permitted under MIT |
| `assets/outpost/icons/icon_256.png` | PNG RGBA (26,957 B) | 256×256 | Procedural icon-only mark | None | Permitted under MIT |

## Unresolved / Historical Notes

- **Previous artwork (replaced):** Earlier Git commits contain prior artwork featuring Creeper faces and a Nether Portal. That artwork has been **completely replaced** in the current working tree. Git history was intentionally not rewritten.
- **Font note:** Rasterized glyphs in `outpost_logo.png`, `outpost_splash.png`, and `source_artwork.jpg` were rendered using the system `Segoe UI` typeface. No `.ttf`/`.otf` font files are bundled or redistributed.
