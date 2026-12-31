# analisador-deck

Analisador de decks de Yu-Gi-Oh! escrito em Rust. Você aponta para um arquivo
`.ydk` (o formato do EDOPro/YGOPro) e ele responde as perguntas que o jogador
realmente faz antes de um torneio: **quantas das minhas mãos abrem com um
starter? com que frequência eu compro carta morta? essa proporção de 3x/2x/1x
está certa?**

É um projeto de portfólio, feito para ser lido. A aposta técnica dele é uma só:
toda a matemática e toda a análise vivem num núcleo sem I/O, que compila tanto
para binário nativo quanto para WebAssembly. O mesmo código que roda no CLI
abaixo roda dentro do navegador, sem backend.

---

## O que ele faz hoje

```console
$ cargo run -p ygo-cli -- analyze exemplos/blue-eyes.ydk

=== exemplos/blue-eyes.ydk ===

Composicao
----------
  main 40 | extra 0 | side 0
  monstros 23 | magicas 15 | armadilhas 2
  proporcoes: 10 carta(s) em 3x, 4 carta(s) em 2x, 2 carta(s) em 1x

Papeis no main deck
-------------------
  extender         3
  filler          22
  garnet           3
  handtrap         3
  starter          9

Chance de abrir (jogando 1o / 2o)
---------------------------------
  starter         9x    74.15% /  80.86%
  extender        3x    33.71% /  39.74%
  handtrap        3x    33.61% /  39.25%
  boardbreaker    0x     0.00% /   0.00%
  garnet          3x    33.89% /  39.55%

Leitura
-------
  74.15% das maos abrem com starter jogando primeiro.
  33.89% das maos trazem ao menos um garnet (carta morta).

Classificacoes de baixa confianca
---------------------------------
  Infinite Impermanence                    filler
  Maxx "C"                                 filler
  Called by the Grave                      filler
  Triple Tactics Talent                    filler
  Trade-In                                 filler
  Master with Eyes of Blue                 filler
  The Melody of Awakening Dragon           filler
  Blue-Eyes Chaos MAX Dragon               filler
  (a classificacao e heuristica; confira estas)
```

Uma mão inicial reproduzível, para inspecionar caso a caso:

```console
$ cargo run -p ygo-cli -- hand exemplos/blue-eyes.ydk --seed 7
Mao de 5 cartas (semente 7):

  Blue-Eyes White Dragon
  Master with Eyes of Blue
  Infinite Impermanence
  Bingo Machine, Go!!!
  The Melody of Awakening Dragon
```

E a hipergeométrica crua, sem precisar de deck nenhum:

```console
$ cargo run -p ygo-cli -- odds --copies 3
Deck de 40 cartas, 3 copias, comprando 5:

  pelo menos 1 .......  33.76%
  pelo menos 2 .......   3.64%
  exatamente 0 .......  66.24%
  copias esperadas ... 0.38
```

Esses 33,76% são o número que todo jogador de Yu-Gi-Oh! conhece de cor, e é
bom sinal que ele apareça sozinho a partir da fórmula.

> A saída do CLI é sem acentos de propósito: terminal no Windows ainda é um
> campo minado de code page. O README, não.

---

## Arquitetura, e por que ela é assim

```
crates/
  ygo-core/   nucleo puro: .ydk, hipergeometrica, Monte Carlo, classificacao
  ygo-data/   cliente HTTP da YGOPRODeck + cache em disco  (a unica camada de I/O)
  ygo-cli/    binario `ygo`: so le argumentos, orquestra e formata
  ygo-wasm/   ponte wasm-bindgen que expoe o nucleo para o navegador
```

A regra que organiza tudo: **`ygo-core` não faz rede, não lê arquivo e não
imprime nada.** Ele recebe dados prontos e devolve estruturas. Não é purismo —
são duas consequências práticas:

1. **Testabilidade sem mock.** Toda a análise é função pura de `(Deck, CardDb)`.
   Os 87 testes do workspace rodam offline, em menos de um segundo, sem subir
   servidor nem fingir resposta de API.

2. **O mesmo código compila para WASM.** E esse é o ponto alto do projeto.

Sobre (2): o caminho preguiçoso para um analisador de deck é um backend que
recebe a decklist, roda a simulação no servidor e devolve JSON. Isso significa
servidor para manter, custo por usuário, latência por clique e limite de taxa
assim que alguém resolver arrastar o slider de iterações.

Como o núcleo não tem I/O, ele não tem nada que impeça `wasm32-unknown-unknown`:
sem `std::fs`, sem sockets, sem `rand` (o PRNG é implementado no próprio crate,
em `rng.rs`, justamente porque `getrandom` em WASM exige configuração extra).
A consequência é que a simulação roda **no navegador do usuário**: o site pode
ser um punhado de arquivos estáticos no GitHub Pages, o custo marginal por
usuário é zero, a decklist nunca sai da máquina dele e 100 mil mãos simuladas
são um laço em WASM, não uma chamada de rede.

O que fica de fora do núcleo é exatamente o que não pode ir para o navegador:
`ygo-data` faz HTTP e escreve cache em disco, e o CLI faz o resto do mundo. A
fronteira não é decorativa — o CI compila `ygo-wasm` para `wasm32-unknown-unknown`
a cada push, então quem quebrar a premissa descobre na hora.

Detalhe deliberado: `ygo-wasm` depende de `ygo-core` **sem** a feature
`parallel`. Rayon em WASM exige cross-origin isolation e um pool de workers;
em vez de arrastar essa complexidade para dentro agora, o paralelismo é uma
feature ligada no nativo e desligada no navegador.

---

## A matemática

**Hipergeométrica exata onde existe forma fechada.** Comprar a mão inicial é
amostragem sem reposição, então "qual a chance de eu ver pelo menos 1 das 3
cópias comprando 5 de 40" tem resposta fechada e não precisa de simulação:

```
P(X ≥ 1) = 1 − C(37,5) / C(40,5) = 0.337635…
```

Os binomiais são calculados como produto incremental
(`C(n,k) = ∏ (n−k+i)/i`), o que evita o overflow que um fatorial direto
causaria, e `P(X ≥ k)` soma sempre a cauda menor, para não acumular erro de
arredondamento. Decks têm no máximo 60 cartas, então `f64` sobra.

**Monte Carlo para condições compostas.** O que o jogador quer de verdade não é
"pelo menos 1 starter". É algo como:

```
(starter >= 1 AND brick <= 1) OR (prosperity >= 1 AND engine >= 2)
```

Conjunção, disjunção e negação sobre vários grupos sobrepostos não têm forma
fechada prática. Para isso existe `simulation.rs`: embaralha a mão, avalia a
árvore de condições, repete. O resultado vem com margem de erro — intervalo de
confiança de 95% pela aproximação normal, o que dá cerca de ±0,3 ponto
percentual em 100 mil iterações.

Duas decisões que valem ser ditas:

- **Uma passada serve para N perguntas.** Embaralhar é caro, avaliar uma
  condição é barato. `simulate_many` embaralha uma vez e testa todas as
  condições naquela mão. É também um Fisher-Yates *parcial*: para comprar 5 de
  40 não há motivo para embaralhar as 40.

- **Determinismo por semente, mesmo em paralelo.** As iterações são fatiadas em
  blocos de tamanho fixo (8192), e cada bloco deriva a própria semente do seu
  índice. Como nenhum bloco depende do estado do anterior, o agendamento de
  threads do Rayon não influencia nada: a mesma semente dá exatamente o mesmo
  número de sucessos, com 1 núcleo ou com 32. Uma simulação que muda de
  resultado entre execuções é uma simulação em que não dá para confiar.

**E as duas coisas se verificam uma à outra.** Há um teste que roda o Monte
Carlo sobre o mesmo cenário que a hipergeométrica resolve exatamente e exige
que os dois batam dentro da tolerância:

```rust
#[test]
fn convergindo_para_a_hipergeometrica() {
    let exato = chance_of_opening(40, 3, 5).unwrap();
    let r = simulate(/* 3 starters em 40 cartas, 200k maos */).unwrap();
    assert!((r.probability - exato).abs() < 0.005);
}
```

Se o embaralhamento tiver viés, ou a fórmula estiver errada, esse teste quebra.

---

## Instalação e uso

Precisa de Rust estável (edição 2024, MSRV 1.85). `rust-toolchain.toml` já
cuida da versão.

```bash
git clone https://github.com/natanmartins/analisador-deck
cd analisador-deck
cargo build --release
```

```bash
# analise completa
cargo run -p ygo-cli -- analyze exemplos/blue-eyes.ydk

# mais iteracoes, ou saida JSON para outra ferramenta consumir
cargo run -p ygo-cli -- analyze exemplos/blue-eyes.ydk --iterations 500000 --json

# uma mao inicial, reproduzivel pela semente
cargo run -p ygo-cli -- hand exemplos/blue-eyes.ydk --seed 7 --size 6

# hipergeometrica avulsa
cargo run -p ygo-cli -- odds --population 40 --copies 3 --draws 5
```

Os dados das cartas vêm da [YGOPRODeck API](https://ygoprodeck.com/api-guide/),
que é pública e não pede chave. Só os passcodes que o deck usa são baixados
(não o dump de 13 mil cartas), e o resultado fica em `.cache/cards.json`:
a primeira execução de um deck faz uma requisição, as seguintes não fazem
nenhuma. `--offline` proíbe qualquer acesso à rede e usa só o cache;
`--cache <dir>` muda onde ele mora.

Para rodar o que o CI roda:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p ygo-wasm --target wasm32-unknown-unknown
```

> Compilar `ygo-data` puxa `ureq` → `rustls` → `aws-lc-sys`, que compila código
> C e **precisa de `cmake`** e de um compilador C no PATH. No Linux:
> `apt install cmake build-essential`. O workflow de CI garante isso
> explicitamente.

---

## Estado atual

Honestamente: o esqueleto está de pé e é sólido, e boa parte da análise
interessante ainda não existe.

**Funciona, com teste:**

- Parser e serializador de `.ydk`, com ida e volta preservando o deck, erro com
  número da linha e tolerância a CRLF/comentários.
- Modelo de deck e validação de tamanhos de zona e de limite de cópias.
- Hipergeométrica completa: `exactly`, `at_least`, `at_most`, esperança.
- Monte Carlo com a AST de condições (`Always`, `Count`, `All`, `Any`, `Not`),
  paralelo e determinístico, com intervalo de confiança.
- Cliente da YGOPRODeck com cache em disco, modo offline, resolução de artes
  alternativas (passcodes diferentes para a mesma carta) e degradação graciosa
  quando o cache está corrompido.
- CLI com `analyze`, `hand` e `odds`, em texto ou JSON.

**Esqueleto só, sendo implementado em paralelo agora:**

| módulo | o que vai ser |
|---|---|
| `dsl` | parser do texto `(starter >= 1 AND brick <= 2) OR …` para a AST que a simulação já aceita |
| `graph` | grafo de dependências: aresta de A para B quando A dá acesso a B |
| `vulnerability` | "eu morro para Droll?", disputa de Normal Summon, ponto único de falha |
| `optimizer` | busca local sobre trocas de 1 cópia para sugerir ratios |
| `diff` | comparação entre duas listas e validação de banlist |
| `ygo-wasm` | a ponte em si: hoje é um arquivo com um comentário |

**O que mais incomoda: a classificação de cartas é heurística, e erra.**

Não existe base de dados que diga "isto é um starter" — isso vive no
conhecimento tácito dos jogadores. O que existe é o texto da carta, e os
padrões de redação da Konami são consistentes o bastante para tirar proveito
(`add 1 … from your Deck to your hand` quase sempre é busca). Mas o resultado
é aproximado, e dá para ver os buracos na própria saída acima:

- **Maxx "C"** e **Infinite Impermanence** saem como `filler`. São duas das
  handtraps mais jogadas do jogo. Maxx "C" escapa porque *manda* a carta da mão
  para o cemitério em vez de *descartar*; Imperm porque ativa da mão sem usar
  nenhuma das palavras que a tabela procura.
- **The Melody of Awakening Dragon** sai como `filler` sendo um starter
  clássico: o padrão de busca exige `add 1`, e ela adiciona *duas* cartas.
- **Blue-Eyes Chaos MAX Dragon**, um monstro de ritual no main deck, sai como
  `filler` em vez de `garnet`.

Ou seja: os 74,15% de starter acima são um piso, não a verdade. Por isso toda
classificação carrega `confidence` e a lista de razões que a produziram, e o CLI
imprime de propósito a seção "classificações de baixa confiança" — a ferramenta
mostra onde ela mesma não confia, em vez de apresentar um número redondo e
torcer para ninguém conferir. A saída de override manual, mencionada na
documentação do módulo, ainda não existe.

Outras lacunas menores, para não ficarem escondidas: `validate_sizes` e
`validate_copies` existem no núcleo mas o comando `analyze` ainda não os chama,
então um deck de 37 cartas é analisado sem reclamação; e a curva de níveis é
calculada e vai no JSON, mas não aparece na saída em texto.

---

## Roadmap

1. `dsl`: o parser de condições. É o que transforma o motor de simulação, que
   já aceita qualquer árvore booleana, em algo que o usuário consegue dirigir.
2. Corrigir a classificação nos casos conhecidos acima e permitir override
   manual por arquivo, com os acertos virando teste de regressão.
3. `vulnerability` e `graph`: sair de "quantas starters eu abro" para "quando
   isso não resolve".
4. `ygo-wasm` + site estático: cole o `.ydk`, veja as probabilidades, nada sai
   do navegador.
5. `optimizer` e `diff`.

---

## Licença

MIT. Veja [LICENSE](LICENSE).

Yu-Gi-Oh! é marca registrada da Konami. Este é um projeto de fã, sem qualquer
vínculo com a Konami, e os dados de cartas vêm da API pública da YGOPRODeck.
