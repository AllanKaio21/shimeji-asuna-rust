# Shimeji-Asuna (Rust)

Reescrita completa, idiomática e nativa para Windows do projeto **Shimeji-Asuna** em Rust, com paridade funcional total em relação à versão Java (`legacy/`, commit `6789875`) e diversas melhorias de arquitetura, renderização e consumo de recursos.

## Principais melhorias na versão Rust

- **Binário nativo sem JVM**: inicialização instantânea e consumo reduzido de memória/CPU.
- **WinRT SMTC nativo**: leitura de música tocando no Windows direto via `windows` crate — **elimina o processo `conf/smtc_worker.ps1` em PowerShell**.
- **Interface transparente anti-aliased**: janelas `UpdateLayeredWindow` (`AC_SRC_ALPHA`, BGRA premultiplicado top-down) com `SpeechBubble` e `StickyNoteOverlay` desenhados em Rust puro via `tiny-skia` + `ab_glyph`.
- **i18n moderno com compatibilidade total**: lê `conf/language*.properties` e aplica overrides em TOML UTF-8 (`conf/locales/en.toml`, `conf/locales/pt-BR.toml`), preservando espaços exatos (ex.: `" e "` em recomendações de LoL).
- **OLE Drag & Drop nativo (`IDropTarget`)**: arraste arquivos para ela "comer" e enviar **exclusivamente à Lixeira** (`SHFileOperationW` + `FOF_ALLOWUNDO`, protegido por `TrashSafetyGuard`) ou arraste texto para criar um post-it.
- **Isolamento de `unsafe`**: `asuna-core`, `asuna-integrations` e `asuna-engine` são 100% Rust seguro; `unsafe` fica confinado apenas às bordas FFI em `asuna-win32` e `asuna-ui`.

## Estrutura do Workspace (6 crates)

| Crate | Responsabilidade |
|---|---|
| `crates/asuna-core` | `AiConfig`, parser `.properties`, `AiMessages` (+ overlay TOML), `Point`/`Rect`, parser `ACTION\|PHRASE`, `MoodSchedule`, `StickyNoteStore`, `TrashSafetyGuard`, `WeatherCondition`. |
| `crates/asuna-integrations` | `LlmService` / `OpenAiCompatibleClient` (async `/chat/completions` multi-provedor com fallback e circuit breaker), `WeatherService` (Open-Meteo), `LolLiveClient` + `LolGameStateTracker` (`127.0.0.1:2999`), `LocalWebhookServer` (`127.0.0.1:45678`). |
| `crates/asuna-win32` | `WindowActivityTracker`, `WindowNudgeService`, `WindowsSmtcMediaProvider` (WinRT nativo), `WindowsFileTrashService` (`SHFileOperationW`), `CursorInteractionController`, `FileDragProximityWatcher`. |
| `crates/asuna-engine` | Parser XML (`actions.xml`/`behaviors.xml`), avaliador `${...}`/`#{...}`, loader/slicer de sprite-sheets BGRA premultiplicado, física 2D, `Affordance` (`PlayGame` + TV CRT) e os 8 behaviors customizados (incl. `CagedState`). |
| `crates/asuna-ui` | Janelas transparentes `UpdateLayeredWindow`, `SpeechBubble`, `StickyNoteOverlay`, tray icon (`Shell_NotifyIconW`), menu de contexto PT-BR, diálogo modal de post-it e OLE `IDropTarget`. |
| `crates/asuna-app` | Binário principal, orquestrador async Tokio (`bridge.rs`), loop desktop 25 FPS (`runtime.rs`), embutimento de `asuna.ico` (`build.rs`) e flags CLI. |

## Como compilar e executar

```powershell
# Compilar em modo release
cargo build --release

# Executar o mascote (diretamente da raiz, onde ficam conf/ e img/)
.\target\release\asuna-app.exe
```

## Flags CLI

```powershell
asuna-app.exe --check-config    # Valida config, i18n, XML, sprites e APIs Win32
asuna-app.exe --test-media      # Consulta mídia atual via WinRT SMTC nativo
asuna-app.exe --test-ai         # Testa avaliação LoL simulada + provedor de IA configurado
asuna-app.exe --headless-smoke  # Executa smoke E2E headless do motor
asuna-app.exe --version         # Exibe a versão
```

## Funcionalidades suportadas

- **IA multi-provedor (OpenAI `/chat/completions`)**: lista ordenada configurável em `conf/ai_providers.json` (sem provedor fixo ou inicialização automática de servidor), fallback automático com circuit breaker (`429`/`503`), respostas no formato `ACTION|PHRASE` e fallback local amigável.
- **League of Legends Live Client Data**: detecta início de partida, abates, multikills, mortes, objetivos, revisão de build e pausa monitores paralelos durante o jogo.
- **Música (SMTC WinRT nativo)**: detecta troca de faixa sem PowerShell.
- **Lixeira segura (Drag & Drop)**: validação `TrashSafetyGuard` (bloqueia pastas de sistema, raízes e o próprio Shimeji) + `SHFileOperationW` com `FOF_ALLOWUNDO`.
- **Post-it (Sticky Note)**: botão do meio, menu de contexto ou arrastar texto, com persistência em `conf/sticky_note.json`.
- **Gaiola (`CagedState`)**: prende/solta a Asuna pelo menu ou arrastando-a para fora.
- **Clima (Open-Meteo)**: checagem periódica com deduplicação diária e `weather_sheet.png`.
- **Mood Schedule**: transições por horário com wrap-around de meia-noite e hot-reload por `mtime`.
- **Interação com Cursor & Window Nudge**: tontura por passadas rápidas, empurrar cursor parado e empurrar janela ativa em foco com segurança.
- **Webhook local (`127.0.0.1:45678`)**: `/health` e `/event` (limite 16 KiB) para hooks de Git/build.
- **`PlayGame` + TV CRT**: spawn de prop transiente sincronizado por `Affordance`.

## Testes e qualidade

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
