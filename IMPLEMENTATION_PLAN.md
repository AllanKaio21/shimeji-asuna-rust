# Plano de Implementação — Shimeji-Asuna em Rust

Este documento define a arquitetura padronizada, o mapeamento completo de Java para Rust, o roteiro em 6 fases e a estimativa honesta de consumo da cota Google AI Pro (Gemini) no Antigravity.

---

## 1. Visão Geral & Padrões de Engenharia

O repositório original (`https://github.com/AllanKaio21/shimeji-asuna`) foi clonado em `legacy/` (ignorado pelo Git) como referência fiel. Os assets de runtime (`conf/`, `img/`, `asuna.ico`, `licence.txt`, `PLAY_GAME_README.md`) foram copiados para a raiz do workspace para manter 100% de compatibilidade com os caminhos relativos originais.

### Arquitetura em Cargo Workspace (6 crates)

| Crate | Responsabilidade | Status |
|---|---|---|
| `crates/asuna-core` | Configuração (`AiConfig`), parser `.properties`, i18n (`AiMessages` + overlay TOML UTF-8 em `conf/locales/`), geometria (`Point`, `Rect`), parser `ACTION\|PHRASE`, `MoodSchedule`, `StickyNoteStore`, `TrashSafetyGuard`, `WeatherCondition`. Rust puro, zero `unsafe`. | **Fase 1 (concluída)** |
| `crates/asuna-integrations` | Cliente async Ollama (`reqwest`/`tokio`), `WeatherService` (Open-Meteo), `LolLiveClient` (TLS self-signed `127.0.0.1:2999`) + `LolGameStateTracker`, `LocalWebhookServer` (`127.0.0.1:45678`). | **Fase 2 (concluída)** |
| `crates/asuna-win32` | `WindowActivityTracker`, `WindowNudgeService`, `WindowsSmtcMediaProvider` (WinRT nativo, sem `smtc_worker.ps1`), `WindowsFileTrashService` (`SHFileOperationW`), `CursorInteractionController`, `FileDragProximityWatcher`. | **Fase 3 (concluída)** |
| `crates/asuna-engine` | Parser XML de `actions.xml`/`behaviors.xml`, avaliador de expressões `${...}`/`#{...}`, carregador/cache de sprites e sprite-sheets (`premultiplied BGRA`), física 2D, máquina de estados com `Affordance` (`PlayGame` + TV CRT) e os 8 behaviors customizados. Zero `unsafe`. | **Fase 4 (concluída)** |
| `crates/asuna-ui` | Janela transparente per-pixel alpha (`UpdateLayeredWindow`), `SpeechBubble` e `StickyNoteOverlay` anti-aliased (`tiny-skia` + `ab_glyph`), tray icon (`Shell_NotifyIconW`) + menu de contexto PT-BR, modal de post-it e OLE `IDropTarget` (arquivos e texto). | **Fase 5 (concluída)** |
| `crates/asuna-app` | Binário principal (`main.rs`), orquestrador async Tokio (`bridge.rs`), loop desktop 25 FPS (`runtime.rs`), `asuna.ico` embarcado (`build.rs`) e flags CLI (`--version`, `--check-config`, `--test-ai`, `--test-media`, `--headless-smoke`). | **Fase 6 (concluída)** |

### Padrões adotados

- **Formatação**: `rustfmt.toml` (`edition = 2021`, `max_width = 100`, `newline_style = "Unix"`).
- **Lints**: `unsafe_code = "warn"` no workspace (isolado apenas onde Win32 exigir na Fase 3/5), `clippy::all` como erro via `cargo clippy --workspace --all-targets -- -D warnings`, `cognitive-complexity-threshold = 30`.
- **Erros**: `thiserror` para erros tipados de biblioteca; zero `unwrap()`/`expect()` em caminhos de produção.
- **Logs**: `tracing` + `tracing-subscriber` com suporte a `RUST_LOG`.
- **Testabilidade**: injeção de dependências via traits/parâmetros explícitos (relógio, mapas de config/i18n, caminhos) para testes determinísticos.

---

## 2. Mapeamento Java → Rust (39 classes em `src/com/asuna/ai/`)

| Classe(s) Java | Destino em Rust |
|---|---|
| `AiConfig` | `asuna-core::config` + `asuna-core::properties` |
| `AiMessages` | `asuna-core::i18n` |
| `ShimejiAiBridge` (`AiAction`, `ParsedReply`, parser) | `asuna-core::action` |
| `MoodScheduleManager` | `asuna-core::mood` |
| `StickyNoteStore` | `asuna-core::sticky_note` |
| `TrashSafetyGuard` | `asuna-core::trash_guard` |
| `WeatherCondition` | `asuna-core::weather` |
| `MiniJson` | Substituído por `serde` + `serde_json` |
| `OllamaManager` | `asuna-integrations::ollama` |
| `WeatherService` | `asuna-integrations::weather` |
| `LolLiveClient`, `LolGameStateTracker` | `asuna-integrations::lol` |
| `LocalWebhookServer` | `asuna-integrations::webhook` |
| `WindowActivityTracker` | `asuna-win32::activity` |
| `NativeWindowApi`, `WindowsNativeWindowApi`, `WindowNudgeService` | `asuna-win32::window_nudge` |
| `MediaSessionProvider`, `MediaSessionTracker`, `WindowsSmtcMediaProvider` | `asuna-win32::media` |
| `FileTrashService`, `WindowsFileTrashService` | `asuna-win32::trash` |
| `PointerProvider`, `CursorInteractionController` | `asuna-win32::cursor` |
| `FileDragProximityWatcher` | `asuna-win32::drag_proximity` |
| `SpriteImageUtils` | `asuna-engine::sprites` |
| `CagedBehavior`, `CursorInteractionBehavior`, `EatAnticipateBehavior`, `EatFileBehavior`, `HoldStickyNoteBehavior`, `MoodSpriteBehavior`, `WeatherSpriteBehavior`, `WindowNudgeBehavior` | `asuna-engine::behaviors` |
| `Shimeji-ee.jar` (física, XML `actions.xml`/`behaviors.xml`, `Affordance`, `PlayGame`) | `asuna-engine::{xml, expr, physics, mascot}` |
| `SpeechBubble` | `asuna-ui::speech_bubble` |
| `StickyNoteOverlay` | `asuna-ui::sticky_note_overlay` |
| `ShimejiDropHandler` | `asuna-ui::drop_target` |
| Tray icon + menu de contexto | `asuna-ui::tray` |
| `AsunaAiLauncher`, `ShimejiAiBridge` (orquestração) | `asuna-app` |
| `AsunaAiTestSuite` | Testes unitários (`#[cfg(test)]`) e de integração em cada crate |

---

## 3. Roteiro em 6 Fases (do mais fácil ao mais complexo)

### Fase 1 — Fundação pura em Rust (`asuna-core` + skeleton `asuna-app`)
- Workspace Cargo padronizado (`Cargo.toml`, `rustfmt.toml`, `clippy.toml`, `.gitignore`).
- Parser `.properties` UTF-8 compatível com Java (comentários `#`/`!`, continuação `\`, escapes e `\uXXXX`).
- `AiConfig` com os 41 campos de `conf/ai_config.properties` (incluindo `cage.sprites_sheet`), clamping e defaults idênticos ao Java.
- `AiMessages` com fallback PT-BR (`conf/settings.properties` + `language_pt_BR.properties` + `language.properties`).
- `AiAction`, `ParsedReply`, `parse_action_and_text` (remove `<think>`, normaliza acentos NFD, suporta `TONTA`/`EMPURRARCURSOR`/`GAIOLA`, trunca em 140 chars).
- `MoodSchedule` com wrap-around de meia-noite (`23 → 6`), hot-reload por `mtime` e transição disparada uma única vez.
- `StickyNoteStore` com normalização, truncamento em 120 chars, escrita JSON e limpeza sem apagar o arquivo.
- `TrashSafetyGuard` com remoção de prefixo Windows verbatim (`\\?\` e `\\?\UNC\`), proteção de raízes, sistema, pasta do Shimeji e pastas-raiz do perfil (permitindo arquivos dentro delas).
- `WeatherCondition` com classificação WMO + temperatura.
- CLI smoke binary `asuna-app` com `--version` e `--check-config`.

### Fase 2 — Integrações HTTP/JSON (`asuna-integrations`)
- `OllamaManager` assíncrono (`reqwest` + `tokio`), timeouts, healthcheck e fallback limpo.
- `WeatherService` (Open-Meteo, polling periódico e cache).
- `LolLiveClient` aceitando certificado TLS self-signed local (`127.0.0.1:2999`) + `LolGameStateTracker` (KDA, dragões, barões, torres, conselhos de build).
- `LocalWebhookServer` em `127.0.0.1:45678` (somente loopback, cooldown e parsing JSON).

### Fase 3 — Integrações Nativas Windows (`asuna-win32`)
- `WindowActivityTracker` (janela em foco via crate `windows`).
- `WindowNudgeService` (`SetWindowPos` seguro, respeitando blacklist/fullscreen).
- `WindowsSmtcMediaProvider` usando WinRT SMTC direto em Rust (elimina o processo `conf/smtc_worker.ps1`).
- `WindowsFileTrashService` via `IFileOperation` / `SHFileOperationW` para a Lixeira.
- `CursorInteractionController` (detecção de giro/tontura e cursor parado).
- `FileDragProximityWatcher`.

### Fase 4 — Motor de Mascote & Física 2D (`asuna-engine`)
- Parser XML de `img/Asuna/conf/actions.xml` e `behaviors.xml` (`quick-xml`).
- Avaliador de expressões `${...}` e `#{...}`.
- Loader e cache de sprites/sprite-sheets (`image`), recorte de sheets (`mood_sheet`, `nudge_sheet`, `sticky_note_sheet`, `weather_sheet`, `cursor_sheet`) e espelhamento horizontal.
- Física 2D (chão, paredes, teto, janela ativa, gravidade, arraste/arremesso).
- Máquina de estados e sincronização de `Affordance` para o prop `PlayGame` (TV CRT).

### Fase 5 — Interface Nativa Windows (`asuna-ui`)
- Janela transparente per-pixel alpha (`UpdateLayeredWindow`, `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW`).
- `SpeechBubble` e `StickyNoteOverlay`.
- Ícone de bandeja (`tray-icon`) e menu de contexto em PT-BR.
- OLE Drag-and-Drop nativo (arquivos → comer/Lixeira; texto → post-it).

### Fase 6 — Orquestração Completa & Empacotamento (`asuna-app`)
- Loop principal conectando `asuna-core`, `asuna-integrations`, `asuna-win32`, `asuna-engine` e `asuna-ui`.
- Flags `--test-ai` e `--test-media`.
- Build `--release` com `asuna.ico` embarcado (`winres`).
- Testes E2E e guia de uso atualizado.

---

## 4. Estimativa de Consumo da Cota Google AI Pro (Gemini)

> **Observação importante:** no Antigravity, o plano **Google AI Pro pago** trabalha com uma **cota compartilhada renovável a cada 5 horas** mais um **limite semanal mais alto** (válida para Gemini Neon, Carbon, Helium, Hydrogen e Orchestrator). O Google não publica uma conversão fixa de tokens → percentual, pois o gasto varia conforme capacidade do servidor, tamanho do contexto acumulado e número de chamadas de ferramenta.

As faixas abaixo assumem uso de **Orchestrator** (**Gemini Neon** planejando + **Gemini Helium** executando) e uso de `/compact` entre fases:

| Fase | Escopo | % estimado de 1 janela de 5h | % estimado da cota semanal Pro |
|---|---|---:|---:|
| **Fase 1** | Clone + setup + `asuna-core` + CLI smoke | ~10–15% | ~1–3% |
| **Fase 2** | `asuna-integrations` (Ollama, LoL, Open-Meteo, Webhook) | ~25–40% | ~4–7% |
| **Fase 3** | `asuna-win32` (Win32, SMTC WinRT, Lixeira, cursor) | ~30–50% | ~5–9% |
| **Fase 4** | `asuna-engine` (XML, expressões, sprites, física, `PlayGame`) | ~40–65% | ~7–12% |
| **Fase 5** | `asuna-ui` (layered window, balão, post-it, tray, OLE DnD) | ~45–70% | ~8–13% |
| **Fase 6** | `asuna-app` completo + E2E + release | ~20–35% | ~3–6% |
| **Total** | **Reescrita completa (6 fases)** | **~1,7–2,8 janelas de 5h** | **~28–50% semanal** |

### Cenários de variação e dicas para economizar cota

- Se você executar tudo usando **apenas Gemini Neon (High)** sem `/compact` ou enfrentar muitas iterações de depuração Win32/UI, o gasto pode subir para **~60–80% da cota semanal Pro**.
- Execute **1–2 fases por janela de 5h** (o projeto inteiro cabe confortavelmente em 2–3 sessões).
- Rode `/compact` ao concluir cada fase para evitar reenviar histórico antigo a cada turno.
- Monitore o consumo real em **Settings > Usage** (App) ou `/usage` (CLI).

---

## 5. Status Final (Todas as 6 fases concluídas!)

- **Repositório Java sincronizado**: `legacy/` está no commit `6789875` (`feat: add cage-trap interaction and complete README documentation`), igual ao `HEAD` remoto.
- **Todas as 6 fases implementadas em Cargo workspace**:
  - **Fase 1 (`asuna-core`)**: config, `.properties`, i18n (+ overlay TOML UTF-8), geometria, `ACTION|PHRASE`, `MoodSchedule`, `StickyNoteStore`, `TrashSafetyGuard`, `WeatherCondition`.
  - **Fase 2 (`asuna-integrations`)**: `OllamaManager`, `WeatherService`, `LolLiveClient` + `LolGameStateTracker`, `LocalWebhookServer`.
  - **Fase 3 (`asuna-win32`)**: `WindowActivityTracker`, `WindowNudgeService`, `WindowsSmtcMediaProvider` (WinRT nativo sem PowerShell), `WindowsFileTrashService` (`SHFileOperationW`), `CursorInteractionController`, `FileDragProximityWatcher`.
  - **Fase 4 (`asuna-engine`)**: XML (`actions.xml`/`behaviors.xml`), avaliador `${...}`/`#{...}`, sprites BGRA premultiplicados, física 2D, `Affordance` (`PlayGame` + TV) e os 8 behaviors customizados.
  - **Fase 5 (`asuna-ui`)**: janelas `UpdateLayeredWindow`, `SpeechBubble` e `StickyNoteOverlay` (`tiny-skia` + `ab_glyph`), tray icon, menu PT-BR, modal de post-it e OLE `IDropTarget`.
  - **Fase 6 (`asuna-app`)**: orquestrador Tokio (`bridge.rs`), loop desktop 25 FPS (`runtime.rs`), `build.rs` (`asuna.ico`), `--headless-smoke`, `README.md` e build `--release`.

