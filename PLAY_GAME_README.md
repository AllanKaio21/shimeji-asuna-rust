# Interação "Jogar videogame" (`PlayGame` / `play_game`)

Esta documentação descreve a nova animação/interação opcional adicionada ao pacote **Shimeji-ee Asuna**.

## Como testar manualmente
- Clique com o **botão direito na Asuna** → **Definir comportamento** → **Jogar videogame**.
- Para ativar/desativar a ação no sorteio automático (idle), use **Comportamentos permitidos** → **Jogar videogame**.
- Certifique-se de que **Transientes** (`Transients=true` em `conf/settings.properties`) esteja habilitado para que o prop da TV seja renderizado.

> **Nota técnica:** como `Shimeji-ee.jar` já está pré-compilado (sem código-fonte Java / `javac` no ambiente), o menu do ícone da bandeja exibe o controle de **Comportamentos permitidos → Transientes**, enquanto a opção manual **Jogar videogame** é exposta diretamente no menu de contexto da personagem (*botão direito na Asuna → Definir comportamento → Jogar videogame*).

## Assets utilizados (`img/Asuna/`)
Todos os arquivos seguem **`128×128` RGBA** com **`ImageAnchor="64,128"`** (base apoiada em `y = 128`), orientados para a esquerda (o Shimeji-ee espelha automaticamente ambas as camadas quando a Asuna olha para a direita).

| Arquivo | Camada | Descrição |
|---|---|---|
| `game_idle_1.png` .. `game_idle_4.png` | Personagem | Asuna sentada segurando o controle (4 frames em loop: foco, inclinação/botão A, direcional, piscar feliz). |
| `tv_play_1.png` .. `tv_play_4.png` | Prop (TV) | TV CRT retrô com mini-console voltada para a Asuna (4 frames de jogo animado na tela, antenas balançando e LED piscando). |
| `tv_popin_1.png` .. `tv_popin_3.png` | Prop (TV) | Entrada rápida pop-in/fade-in (60%/40% → 88%/78% → 104%/96%). |
| `tv_fadeout_1.png` .. `tv_fadeout_3.png` | Prop (TV) | Saída suave fade-out com efeito clássico CRT de desligamento (linha branca horizontal). |
| `tv_empty.png` | Prop (TV) | Frame `128×128` 100% transparente usado em `TvDestroy` (`SelfDestruct`) para ocultar a TV imediatamente ao interromper. |

Para substituir qualquer sprite por arte customizada, basta sobrescrever o arquivo correspondente em `img/Asuna/` mantendo o tamanho `128×128` RGBA e a base dos pés/TV em `y = 128`.

## Como ajustar peso e duração
- **Peso no sorteio idle:** em `img/Asuna/conf/behaviors.xml`, edite o atributo `Frequency` de `<Behavior Name="PlayGame" Frequency="60" ... />`.
  - Valor maior = aparece mais vezes quando parada no chão/janela.
  - `Frequency="0"` = desativa do sorteio automático, mantendo apenas o disparo manual no menu.
- **Duração da partida:** em `img/Asuna/conf/actions.xml`, dentro de `PlayGameRun`:
  - `Duration="${150 + Math.random()*225}"` (a `40 ms/tick` = 25 ticks/s → **6s a 15s** aleatórios).
- **Espaçamento e checagem de borda:**
  - A TV nasce em `BornX="-96"`, `BornY="0"` (mesmo `floor_y`).
  - A ação exige **160 px livres à frente** e **64 px atrás** (clamped à área visível `workArea` e à largura da janela de apoio).
  - Se não couber na direção atual mas couber na direção oposta, `PlayGameAutoFlip` inverte automaticamente para o centro antes de iniciar; se não couber em nenhum lado, a ação é ignorada sem cortar a TV.

## Sincronização e interrupção imediata
- Durante `PlayGameSpawnTV` e `PlayGameLoop`, a Asuna publica `Affordance="PlayGameActive"`.
- Ao encerrar naturalmente (`PlayGameEnd`, 6 ticks), publica `Affordance="PlayGameFadeOut"` para a TV executar `TvFadeOut` antes de se autodestruir.
- Se o usuário **clicar/arrastar** a Asuna (`Dragged`), ou se a **janela de apoio fechar/mover** (`LostGroundException` / `dleft != 0 || dtop != 0`), ambas as affordances desaparecem imediatamente e a TV pula `TvFadeOut`, exibe `tv_empty.png` e executa `SelfDestruct` (`dispose()`).
