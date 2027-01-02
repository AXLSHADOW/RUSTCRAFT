# OUTPOST Milestones

Tracking progress across Phases 1–10. Only completed and verified items are marked `[x]`.

## Phase 1 — Foundation
- [x] Inspect repository and system environment
- [ ] Verify Rust toolchain installed (`rustc` / `cargo` not yet present on machine)
- [x] Complete architecture document (`docs/ARCHITECTURE.md`)
- [x] Milestone checklist (`docs/MILESTONES.md`)
- [x] External API requirements (`docs/EXTERNAL_APIS.md`)
- [x] Security & privacy risk assessment (`docs/SECURITY.md`)
- [x] Modular Cargo workspace (25 `outpost-*` crates)
- [x] Native Rust + Bevy 0.20.1 launcher UI shell (Play, Accounts, Installations, Settings, Logs & Diagnostics, About, Changelog)
- [x] Remove obsolete React/Vite/Tauri 2 frontend prototype
- [x] External Cargo build directory configuration (`.cargo/config.toml` → `../OUTPOST-BUILD`)
- [x] Offline-first provider isolation & cached version discovery/inspection
- [ ] Build initial Bevy voxel game window (`outpost-client`)
- [ ] Run `cargo check` and `cargo test --workspace`

## Phase 2 — Launcher Core
- [ ] Persistent launcher settings (theme, accent/gradient, layout, language, performance mode)
- [ ] Full navigation (12 tabs, reorder/hide/default, keyboard shortcuts)
- [ ] Dashboard (branding, selected account, avatar, play button, recent instances, downloads, quick actions)
- [ ] Account manager UI + OS keyring integration
- [ ] Instance manager (create wizard, duplicate, rename, delete, pin, search, sort, filter)
- [ ] Storage management (custom data dir, cache clear, orphaned cleanup)

## Phase 3 — Playable Game
- [ ] Chunk engine (16×16×16 sections)
- [ ] Greedy meshing with face culling & ambient occlusion
- [ ] Frustum culling & texture atlas
- [ ] Async terrain generation (biomes, caves, ores, trees, rivers, oceans, mountains)
- [ ] Player controller & AABB physics
- [ ] Block mining & placement with raycasting
- [ ] Atomic world save/load

## Phase 4 — Gameplay
- [ ] Inventory & hotbar
- [ ] Crafting system & recipe registry
- [ ] Game modes (Survival, Creative, Adventure, Spectator)
- [ ] Day/night cycle & weather
- [ ] Mobs, animals, NPCs
- [ ] Audio integration (Kira)

## Phase 5 — Offline Functionality
- [ ] Multi-profile offline accounts with deterministic UUIDv5
- [ ] Local avatars & skin gallery
- [ ] Offline single-player worlds (create, duplicate, rename, backup, restore, export/import)
- [ ] Local LAN discovery & play

## Phase 6 — Multiplayer
- [ ] Headless dedicated server (`outpost-server`)
- [ ] Offline auth modes (username-only with warning, username+password, whitelist, invite-only)
- [ ] Player state & chunk synchronization over QUIC
- [ ] Permissions, admin roles, bans, chat moderation
- [ ] Graceful shutdown, auto-save, backups

## Phase 7 — Online Services
- [ ] Native Outpost account service (Argon2id passwords, email verify, optional 2FA, sessions)
- [ ] Microsoft OAuth2 + PKCE integration (requires user-registered Azure App ID)
- [ ] Verified server-side identity validation
- [ ] Public server directory & browser
- [ ] Friends system, invites, blocking, reporting

## Phase 8 — Content Ecosystem
- [ ] Content browser UI + provider adapters (Outpost native, Modrinth, CurseForge)
- [ ] Automatic dependency resolution & conflict detection
- [ ] Download engine (concurrent, resumable, SHA-256 verification, atomic replace)
- [ ] Native Outpost modding API + WASI sandbox
- [ ] Malware hash screening & signature verification

## Phase 9 — Advanced Launcher
- [ ] `.rcpack` import/export wizard
- [ ] Notifications center with per-category preferences
- [ ] Virtualized live console & crash analysis
- [ ] Customization live preview (solid/gradient accents, light/dark, backgrounds)
- [ ] Discord Rich Presence (opt-in, privacy-safe)
- [ ] Localization (English & Hindi complete translation tables)

## Phase 10 — Production Readiness
- [ ] Security audit & fuzzing on protocol/archive parsers
- [ ] Performance benchmarks (Ryzen 5 5600G, RX 6600 XT, 16 GB RAM, Windows 11)
- [ ] End-to-end automated tests
- [ ] Signed update manifests & rollback testing
- [ ] Windows release packaging (MSI/NSIS installer)
