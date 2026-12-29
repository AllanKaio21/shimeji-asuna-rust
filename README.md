# Shimeji-Asuna (Rust)

Mascote de desktop nativo para Windows reescrito em **Rust**, inspirado no conceito clássico de **Shimeji / Shimeji-ee** (sem JVM), com interface transparente `UpdateLayeredWindow`, painel de configurações em `egui`, suporte multi-provedor a APIs de IA compatíveis com OpenAI (`/chat/completions`) e integrações locais para Windows.

> **Aviso de não afiliação:** este é um projeto independente e não oficial, sem afiliação com os autores originais de Shimeji / Shimeji-ee nem com os detentores de direitos autorais/marcas de qualquer personagem representado.

## Prévia visual

*Screenshots/GIFs ainda não foram adicionados ao repositório — contribuições ou capturas serão adicionadas futuramente.*

## Principais funcionalidades

- **Motor nativo em Rust (sem JVM)**: binário leve `shimeji.exe` com física 2D, leitura de `actions.xml`/`behaviors.xml`, sprite-sheets e sincronização de `Affordance` (`PlayGame` + TV CRT).
- **Interface Windows transparente**: janelas `UpdateLayeredWindow` (`AC_SRC_ALPHA`, BGRA premultiplicado), `SpeechBubble`, `StickyNoteOverlay` e menu de contexto tematizado (`tiny-skia` + `ab_glyph`).
- **Studio de Configurações (`egui`)**: abas para Geral (nome dinâmico, idioma, escala, opacidade, inicialização com Windows), Comportamentos/Ações, Janelas Interativas (whitelist/blacklist), IA & integrações, Humor por horário, Tema & Menu e Estatísticas.
- **IA multi-provedor (`/chat/completions`)**: lista ordenada configurável em `conf/ai_providers.json` (sem provedor fixo ou inicialização automática de servidor), fallback automático em erros de rede/timeout/HTTP `429`/HTTP `5xx`/JSON inválido ou vazio, circuit breaker temporário (`60s` para `429`/`503`) e frases locais de fallback.
- **Integrações locais no Windows**:
  - **Música (WinRT SMTC nativo)**: leitura direta da mídia atual sem PowerShell externo.
  - **League of Legends Live Client Data** (`127.0.0.1:2999`): eventos de partida e avaliação de build.
  - **Lixeira segura (OLE Drag & Drop)**: arrastar arquivos move exclusivamente para a Lixeira (`SHFileOperationW` + `FOF_ALLOWUNDO`), protegido por `TrashSafetyGuard`.
  - **Post-it (`conf/sticky_note.json`)**, **Gaiola (`CagedState`)**, **Clima (Open-Meteo)**, **Mood Schedule (`conf/mood_schedule.json`)**, **Interação com cursor**, **Window Nudge** e **Webhook local** (`127.0.0.1:45678`, `/health` e `/event`).
- **i18n moderno**: suporte a `en` e `pt-BR` via arquivos `.properties` + overlays UTF-8 em `conf/locales/`.

## Requisitos

- **Windows 10 ou Windows 11**
- **Rust `>= 1.80`** (toolchain `x86_64-pc-windows-msvc`)

## Como compilar e executar

```powershell
# Compilar em modo release
cargo build --release

# Executar a partir da raiz do projeto (onde ficam conf/ e img/)
.\target\release\shimeji.exe
```

## Configuração de IA (sem expor chaves)

1. Copie o arquivo de exemplo para `conf/ai_providers.json` (já listado no `.gitignore` para nunca ser versionado):

   ```powershell
   Copy-Item conf/ai_providers.example.json conf/ai_providers.json
   ```

2. Defina suas chaves de API como **variáveis de ambiente** no sistema (recomendado) e referencie-as no JSON com `"env:NOME_DA_VARIAVEL"`, `${NOME_DA_VARIAVEL}` ou deixe `""` para endpoints locais sem autenticação:

   ```powershell
   setx GEMINI_API_KEY "sua-chave-aqui"
   ```

3. Alternativamente, adicione, reordene, ative/desative e teste provedores diretamente pela interface gráfica em `.\target\release\shimeji.exe --settings` (aba **IA & ai_config**).

> **Dica de privacidade:** `conf/ai_config.properties` inclui campos opcionais de cidade/coordenadas para o clima (`weather.city`, `weather.latitude`, `weather.longitude`) e personalidade (`ai.system_prompt`). Revise ou limpe esses valores antes de publicar ou compartilhar sua configuração.

## Flags CLI

| Flag | Descrição |
|---|---|
| `--gui` | Inicia o mascote no desktop (padrão sem argumentos) |
| `--settings` | Abre o Studio de Configurações, Temas e Comportamentos |
| `--panel` | Abre o painel rápido da bandeja |
| `--stats` | Abre a aba de Estatísticas e Sobre |
| `--base-dir PATH` | Define o diretório base contendo `conf/` e `img/` |
| `--check-config` | Valida configuração, i18n, XML, sprites e APIs Win32 |
| `--test-ai` | Testa avaliação LoL simulada + provedor de IA configurado |
| `--test-media` | Consulta a mídia atual via WinRT SMTC nativo |
| `--headless-smoke` | Executa teste E2E headless do motor e fallbacks |
| `--validate-all` | Executa a suíte completa de validação `[1/9..9/9]` |
| `--version`, `-V` | Exibe a versão |
| `--help`, `-h` | Exibe a ajuda |

## Estrutura do workspace (6 crates)

| Crate | Responsabilidade |
|---|---|
| `crates/asuna-core` | `AiConfig`, parser `.properties`, `AiMessages` (+ overlay TOML), geometria, parser `ACTION\|PHRASE`, `MoodSchedule`, `StickyNoteStore`, `TrashSafetyGuard`, `WeatherCondition`, `ThemeConfig`. |
| `crates/asuna-integrations` | `LlmService` / `OpenAiCompatibleClient` (async `/chat/completions` multi-provedor com fallback e circuit breaker), `WeatherService` (Open-Meteo), `LolLiveClient` + `LolGameStateTracker`, `LocalWebhookServer`. |
| `crates/asuna-win32` | `WindowActivityTracker`, `WindowNudgeService`, `WindowsSmtcMediaProvider` (WinRT nativo), `WindowsFileTrashService` (`SHFileOperationW`), `CursorInteractionController`, `FileDragProximityWatcher`, registro de inicialização. |
| `crates/asuna-engine` | Parser XML (`actions.xml`/`behaviors.xml`), avaliador `${...}`/`#{...}`, loader/slicer BGRA premultiplicado, física 2D, `Affordance` (`PlayGame` + TV CRT) e os 8 behaviors customizados. |
| `crates/asuna-ui` | Janelas `UpdateLayeredWindow`, `SpeechBubble`, `StickyNoteOverlay`, tray icon, menu de contexto tematizado, diálogo de post-it, OLE `IDropTarget` e Settings Studio (`egui`). |
| `crates/asuna-app` | Binário `shimeji.exe`, orquestrador Tokio (`bridge.rs`), loop desktop 25 FPS (`runtime.rs`), servidor de controle local (`control.rs`), ícone embutido (`build.rs`) e CLI. |

`asuna-core`, `asuna-integrations` e `asuna-engine` são 100% Rust seguro; blocos `unsafe` ficam isolados às bordas FFI em `asuna-win32` e `asuna-ui`.

## Testes e qualidade

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Créditos e atribuição

- Conceito original de desktop mascot **Shimeji** por **Yuki Yamada (Group Finity)**.
- Melhorias de formato/comportamento **Shimeji-ee** por **Shimeji-ee Group**, **Kilkakon** (`https://kilkakon.com`) e contribuições de **TigerHix**.
- Consulte [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) para os avisos completos de terceiros e diferenças em relação às bibliotecas da versão Java original.

## Licença e assets de terceiros

- O código-fonte Rust em `crates/`, scripts de build e documentação deste repositório são licenciados sob a **Licença MIT** — veja [LICENSE](LICENSE).
- A Licença MIT **não cobre** sprites, ilustrações, ícones ou marcas de personagens de terceiros (incluindo `img/` e `asuna.ico`), cujos direitos pertencem exclusivamente aos respectivos titulares.
