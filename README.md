# analisador-deck

Analisador de decks de Yu-Gi-Oh! escrito em Rust. Você aponta para um `.ydk`
(EDOPro/YGOPro) ou cola a exportação do YGOPRODeck — a lista de cartas ou o
JSON do Tabletop Simulator — e ele responde as perguntas que o jogador
realmente faz antes de um torneio: **quantas das minhas mãos abrem com um
starter? com que frequência eu compro carta morta? essa proporção de 3x/2x/1x
está certa?**

**[Abrir o analisador](https://natanmkz.github.io/analisador-deck/)** — roda
inteiro no navegador, sem backend: cole um `.ydk` ou a exportação do
YGOPRODeck e a simulação acontece na sua máquina.

[![CI](https://github.com/NatanMkz/analisador-deck/actions/workflows/ci.yml/badge.svg)](https://github.com/NatanMkz/analisador-deck/actions/workflows/ci.yml)
[![Pages](https://github.com/NatanMkz/analisador-deck/actions/workflows/pages.yml/badge.svg)](https://github.com/NatanMkz/analisador-deck/actions/workflows/pages.yml)

É um projeto de portfólio, feito para ser lido. A aposta técnica dele é uma só:
toda a matemática e toda a análise vivem num núcleo sem I/O, que compila tanto
para binário nativo quanto para WebAssembly. O mesmo código que roda no CLI
abaixo roda dentro do navegador, sem backend.

---

## O que ele faz hoje

```console
=== exemplos/blue-eyes.ydk ===

Composicao
----------
  main 40 | extra 0 | side 0
  monstros 24 | magicas 14 | armadilhas 2
  proporcoes: 11 carta(s) em 3x, 2 carta(s) em 2x, 3 carta(s) em 1x

Papeis no main deck
-------------------
  consistency      7
  filler           8
  garnet           3
  handtrap        12
  interaction      1
  starter          9

Curva de niveis
---------------
  nivel 1  10  ##########
  nivel 2  3   ###
  nivel 3  3   ###
  nivel 8  8   ########

Chance de abrir (jogando 1o / 2o)
---------------------------------
  starter         9x    74.05% /  80.80%
  extender        0x     0.00% /   0.00%
  handtrap       12x    84.93% /  90.21%
  boardbreaker    0x     0.00% /   0.00%
  consistency     7x    64.01% /  71.07%
  interaction     1x    12.66% /  15.00%
  garnet          3x    33.89% /  39.55%

Leitura
-------
  74.05% das maos abrem com starter jogando primeiro.
  33.89% das maos trazem ao menos um garnet (carta morta).

Classificacoes de baixa confianca
---------------------------------
  Master with Eyes of Blue                 starter
  The Melody of Awakening Dragon           filler
  Blue-Eyes Chaos MAX Dragon               filler
  Bingo Machine, Go!!!                     filler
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

## De onde vem a decklist

Os três formatos são aceitos em qualquer comando, e o formato é detectado pelo
conteúdo — não pela extensão:

```bash
cargo run -p ygo-cli -- import lista-do-ygoprodeck.txt -o deck.ydk
cargo run -p ygo-cli -- analyze exportado-do-tabletop.json
```

O detalhe que custa caro é que **os três sabem coisas diferentes sobre em que
zona cada carta está**, e tratá-los como equivalentes produz deck errado em
silêncio:

| Formato | Identifica a carta por | Zonas |
| --- | --- | --- |
| `.ydk` | passcode | informa e acerta |
| Lista textual do YGOPRODeck | nome | informa e **erra** |
| JSON do Tabletop Simulator | passcode | não informa |

A lista textual erra de verdade, não em tese. Numa exportação real do
YGOPRODeck as 71 cartas saíram todas sob `== MONSTER CARDS (71 cards) ==`, com
`SPELL`, `TRAP` e `EXTRA DECK` zerados — havendo Terraforming e Chaos Angel na
lista. Por isso os cabeçalhos são conferidos contra a base e descartados quando
mentem: as zonas são refeitas pela moldura de cada carta, e o usuário é avisado.

O que **não** dá para resolver é separar main de side quando a origem não
marcou a seção. Não há heurística honesta: são passcodes soltos na mesma lista.
A importação põe tudo no main e diz isso em voz alta, em vez de chutar.

### O passcode canônico

O campo `id` da resposta do YGOPRODeck não serve como identidade da carta: a
API devolve o registro de uma arte ou de outra conforme a consulta. Ghost Ogre
& Snow Rabbit vem como `59438930` numa busca por nome isolada e como
`59438931` (arte alternativa) quando o nome vai num lote — e `card_images` nem
vem ordenado.

Isso foi descoberto importando o mesmo deck pelos dois formatos e comparando o
resultado: deveriam ser idênticos, e não eram. A identidade usada é o **menor**
passcode entre todas as artes, porque arte alternativa recebe numeração
posterior à da impressão original. Numa consulta por `id` a própria API já
filtra as artes, então quem escreveu um passcode específico no `.ydk` continua
com ele.

## O deck como ele é olhado

Depois de ler a lista, o site mostra as cartas: main deck agrupado em
monstros, mágicas e armadilhas, extra deck agrupado por moldura (fusion,
synchro, xyz, link) e side deck, cada um com a contagem. O selo no canto
aparece só quando a banlist restringe — um "3" em 90% das cartas não
informaria nada.

A ordenação é estável e usa a primeira aparição de cada passcode como critério
secundário. Isso mantém as cópias lado a lado sem ordenar por nome, preservando
a ordem em que você montou o deck. Um passcode que a base não conheceu aparece
como lacuna tracejada, em vez de sumir e virar só um número a menos lá embaixo.

### De onde vêm as imagens

As cartas do deck de exemplo — as únicas que todo visitante carrega — estão
em `web/public/cartas/` e saem do próprio domínio. São 16 imagens, 460 kB.

Isso existe porque o guia da API pede, com todas as letras, que não se faça
hotlink: *"Please download and re-host the images yourself"*, sob pena de
bloqueio de IP, e *"only pull an image once and then store it locally"*.

Quem baixa é `web/scripts/baixar-imagens.mjs`, rodado à mão:

```bash
npm --prefix web run imagens              # o deck de exemplo
npm --prefix web run imagens -- a.ydk b.ydk
```

Rodar à mão é a escolha certa, não preguiça de automatizar: no CI o script
puxaria as mesmas imagens a cada push, que é exatamente o que o guia
desaconselha. Imagem que já está em disco não é baixada de novo, e o
manifesto gerado (`web/src/lib/cartas-locais.ts`) reflete o que está em
disco, não o que foi pedido — uma carta que falhou no download não entra
nele, senão o site apontaria para um 404 local em vez de cair na reserva.

Um deck colado pode ter carta que não está ali, e essa cai na YGOPRODeck,
com `cards_small` e `loading="lazy"`. É uma vez por visitante, não a cada
visita, e o cabeçalho da seção diz quantas são. Não dá para fazer melhor num
site estático sem baixar o jogo inteiro.

As imagens são copyright 4K Media / Konami.

## Quando a heurística erra

A classificação por papel é heurística: lê o texto da carta e chuta. Acerta
bastante e erra de vez em quando, e quando errava não havia o que fazer — um
papel errado contamina a taxa de abertura, a vulnerabilidade, o otimizador e
as cores do grafo de uma vez só, porque todos leem do mesmo lugar.

O `--papeis` do CLI e o painel “Corrigir papéis” no site são a válvula de
escape. Uma linha por carta:

```text
# Bingo Machine busca três cartas; aqui ela inicia a linha
Bingo Machine, Go!!! = starter
89631139 = filler
```

A chave é o passcode ou o nome em inglês, comparado de forma normalizada —
aspas curvas e espaço duplo, que é o que se ganha copiando de um site, não
atrapalham. O passcode ganha do nome quando os dois apontam para a mesma
carta, porque quem escreveu o passcode foi mais específico de propósito.

No deck de exemplo, duas correções levam a taxa de abertura de 74,0% para
85,1% e zeram o garnet. Esse salto é a medida de quanto uma classificação
errada estava custando.

Três decisões sobre erro, que importam mais que o formato:

Erro de sintaxe aponta a **linha** e, no caso de papel inválido, lista os
válidos. Uma chave repetida é erro em vez de "a última vence", porque ordem é
o tipo de regra que ninguém lembra ao editar o arquivo.

Uma entrada que não casa com nenhuma carta do deck **não** é erro — o mesmo
arquivo serve para vários decks — mas é reportada, com a grafia original. Sem
esse aviso, "digitei o nome errado" e "esta carta não está neste deck" são
indistinguíveis, e a pessoa segue lendo números errados achando que corrigiu.

No site, o texto é validado enquanto você digita, mas o selo de "correções
ativas" conta o que está **aplicado**, não o rascunho: ele fica ao lado dos
números que aquelas correções produziram, e contar o rascunho faria a tela
dizer duas coisas opostas ao mesmo tempo.

## As correções viram teste

Cada linha que você escreve num arquivo de papéis é um julgamento humano
sobre uma carta — dado rotulado à mão, que é caro. Até aqui era descartado
depois de usado. `ygo casos` o transforma em suíte de regressão:

```bash
ygo casos --papeis-de exemplos/papeis-exemplo.txt
ygo casos --papeis-de a.txt --papeis-de b.txt --conferir
```

### Por que o teste não cobra acerto

O desenho óbvio seria guardar `(carta, papel certo)` e exigir que `classify`
acerte. Isso nasce vermelho: **todo caso aqui é, por definição, um caso que a
heurística errou.** A suíte ficaria quebrada desde o primeiro registro, e
ninguém poderia acrescentar um caso sem antes consertar a heurística — então
ninguém acrescentaria nenhum, e os dados continuariam no lixo.

Cada caso guarda duas respostas: a sua (`expected`) e a que a heurística deu
quando o caso foi gravado (`heuristic`). O teste cobra que a segunda **não
mude**:

| Situação | O que acontece |
| --- | --- |
| Registrar um erro conhecido | Build segue verde; o erro fica documentado |
| Estragar o que funcionava | Build quebra — é para isto que a suíte existe |
| Consertar a heurística | Build quebra também, de propósito |

O terceiro caso é deliberado. Uma melhora que não é registrada some, e na
regressão seguinte ninguém sabe que existia. Quebrar obriga a gravar o novo
estado e deixa a melhora no histórico.

A acurácia sai no relatório para dar para medir progresso em vez de achismo.
Ela é baixa por construção — o conjunto só tem cartas em que a heurística
errou alguma vez, então não é a acurácia dela no geral, e serve para comparar
com ela mesma ao longo do tempo.

### Detalhes que importam

O caso guarda a **carta inteira**, não só o passcode. O teste roda offline e
tem de ser determinístico: se dependesse da rede, uma mudança na base da
YGOPRODeck viraria falha de regressão aqui, culpando o código errado. O
arquivo entra por `include_str!`, em tempo de compilação, para `ygo-core` não
passar a fazer I/O justamente nos testes.

As notas que você escrever no arquivo **sobrevivem à regeneração** — são o
único registro de *por que* você discordou. Uma chave que não resolve para
carta nenhuma é erro, não aviso: um julgamento perdido em silêncio só faz a
suíte encolher sem ninguém notar.

## De que o deck morre

O comando `vuln` e a seção equivalente no site respondem três perguntas que a
taxa de abertura esconde, todas condicionadas a **a mão funcionava** — sem esse
condicionamento os números não se comparam entre si.

```console
$ ygo vuln exemplos/blue-eyes.ydk

Vulnerabilidade
---------------
  mao jogavel:  74.05%  (starter >= 1)

Dependencia de carta unica
--------------------------
  Fracao das maos jogaveis que param de funcionar sem a carta.
      19.52%  3x  Sage with Eyes of Blue
      19.41%  3x  Master with Eyes of Blue
      19.27%  3x  The White Stone of Ancients

Disputa pela Normal Summon
--------------------------
  3 cartas distintas, 9 copias competindo em mao de 5
  duas ou mais:         31.14%  <- uma delas nasce morta
  copias mortas/mao:   0.38
```

Três leituras, em ordem de quem controla o problema: o que depende de você
(uma carta insubstituível), o que depende do oponente (handtraps) e o atrito
mecânico do turno (a única Normal Summon).

A parte das handtraps é a mais delicada, e por isso cada número vem com o
modelo que o produziu escrito ao lado, no terminal e na tela. Não há motor de
regras aqui: Ash é aproximada tirando uma cópia de buscador da mão, Nibiru
pelo tamanho do motor na mão. São heurísticas com limite conhecido, e um
número sem a ressalva venderia uma precisão que elas não têm.

Um caso merece atenção especial. Quando a condição de mão jogável depende do
mesmo grupo que a handtrap ataca — o padrão, já que `starter >= 1` e o grupo
que busca costumam coincidir — remover o grupo inteiro quebra a mão **por
definição**. Droll marca 100% nesses casos, e esse 100% é teto, não medida. A
ferramenta diz isso explicitamente em vez de deixar o número falar sozinho.

O aviso não é um rótulo fixo: ele acompanha a condição. Trocando o combo para
`handtrap >= 1`, que não depende de nenhum buscador, Ash e Droll caem de 58% e
100% para zero e o aviso some. É exatamente por isso que a condição é
editável, no `--combo` do CLI e num campo na própria página. A validação ali é
instantânea porque conferir uma condição é só um parse, enquanto medi-la custa
centenas de milhares de mãos — o erro aparece enquanto você digita, não depois
de esperar o cálculo. Os nomes de grupo aceitos vêm do núcleo (`Role::ALL`),
não de uma lista mantida à parte no site.

A disputa de Normal Summon é a única das três que não é simulada: é
hipergeométrica exata, incluindo o valor esperado de cópias mortas,
`E[max(0, X-1)]`.

## Trocas que valem a pena

O comando `optimize` e a seção equivalente no site fazem busca local: trocam
uma cópia de cada vez, enquanto o ganho sobreviver ao ruído.

```console
$ ygo optimize exemplos/blue-eyes.ydk

Trocas aplicadas
----------------
  1. -1 Blue-Eyes White Dragon  ->  +1 Infinite Impermanence
     score +0.1006 (margem 0.0055, 200000 maos)
       abre com starter         74.11% ->   74.11%  (+0.00 pp)
     * compra garnet            33.87% ->   23.81%  (-10.06 pp)

Resultado
---------
  score 0.4024 -> 0.6149  (+0.2125)
  parou porque: nenhuma troca vizinha melhorou o score
  (trocas que zerariam um grupo do objetivo foram descartadas;
   use --permitir-esvaziar para considera-las)
```

Sem pool explícito, as candidatas a entrar são as cartas que já estão no main:
é ajuste de ratio, não construção de deck. `--com-side` traz o side para a
disputa.

Duas defesas contra ruído importam mais que a busca em si. A primeira é
**common random numbers**: todas as variantes usam a mesma semente, então a
diferença entre elas é a troca, não o sorteio. A segunda é a margem de erro de
95% em cada delta, mostrada ao lado do número — o `*` no terminal e o `●` no
site marcam o que sobreviveu. Sem isso o otimizador vira gerador de
superstição, perseguindo ganhos de 0,1 pp que são ruído de Monte Carlo.

Ele também se recusa a zerar um grupo citado no objetivo, e diz que se
recusou. Parar com uma cópia de garnet ainda no deck parece defeito quando a
ferramenta não explica que descartou a troca de propósito.

O deck nunca é alterado: o relatório é uma sugestão.

## Sinergia que foi medida

O resto da ferramenta infere sinergia lendo o texto da carta. Isso acerta o
que está escrito — "busca um monstro Blue-Eyes" — e é cego para o que não
está: duas cartas que todo mundo joga junto porque funciona, sem que nenhuma
mencione a outra.

`ygo sinergia` mede isso num corpus de decks:

```bash
ygo sinergia ./meus-decks
ygo sinergia ./meus-decks --min-lift 2.0 --max-q 0.01 --json
```

O corpus é uma pasta de `.ydk`, lida recursivamente. **A ferramenta não baixa
listas de lugar nenhum** — veja [De onde não vêm as listas](#de-onde-não-vêm-as-listas).

### Dois números, e por que são dois

`lift` é o tamanho do efeito: 3,0 significa que o par aparece junto três vezes
mais do que apareceria se as escolhas fossem independentes.

Sozinho ele mente. Duas cartas que aparecem em dois decks, os mesmos dois, dão
lift enorme e não provam nada. Por isso cada par também leva um p-valor pelo
**teste exato de Fisher** — que é a mesma hipergeométrica que o resto do
projeto usa para "qual a chance de abrir com esta carta", com a população
sendo o corpus, os sucessos os decks que têm A e as compras os decks que têm B.

E há um terceiro número implícito, que é onde quase toda ferramenta caseira
erra. Um corpus de 300 cartas gera cerca de 45 mil pares; a 5%, o acaso
sozinho entrega ~2 250 pares "significativos". Sem corrigir, a lista de
sinergias seria majoritariamente ruído com cara de descoberta. O `q` é o
p-valor ajustado por **Benjamini-Hochberg sobre todos os pares examinados**,
e não só sobre os que sobreviveram aos filtros — filtrar primeiro e corrigir
depois é escolher os casos extremos e então perguntar se são extremos.

### Quando a resposta é "não sei"

A ferramenta distingue três situações, porque elas querem dizer coisas
diferentes:

| Veredito | Significa |
| --- | --- |
| Encontrou | Há pares acima do acaso |
| Nada acima do acaso | O corpus dá conta, e a resposta tem conteúdo: estas cartas não se agrupam |
| Corpus pequeno demais | Nem um par perfeito passaria; o problema é o tamanho, não as cartas |

No terceiro caso ela diz quantos decks seriam precisos — um piso otimista,
calculado supondo o par mais extremo possível.

### Como sei que funciona

Além dos testes de unidade, a cauda hipergeométrica em espaço logarítmico é
conferida contra a `hypergeom` já testada do projeto, para todo `n` até 99 e
todas as margens: são a mesma conta por caminhos diferentes, e divergir
significa que uma das duas está errada. O espaço logarítmico existe porque
`binomial` em `f64` passa de 1e308 por volta de mil decks e vira `NaN` — que
não apareceria como erro, apareceria como par faltando na lista.

A validação de ponta a ponta usa um corpus sintético com sinergia plantada:
60 decks, dois núcleos de 8 cartas em 30 decks cada, mais 3 staples presentes
em todos e 27 cartas de ruído sorteadas. De 1 035 pares examinados, a
ferramenta aprovou exatamente os 56 pares plantados — nenhum par cruzado,
nenhuma staple, nenhum ruído.

### De onde não vêm as listas

Decks de torneio seriam o corpus ideal, e a fonte óbvia está fechada. A
política de decklists da YGOPRODeck diz que não condona a raspagem das listas
deles, que a restrição *"applies to all automated scripts, bots, crawlers, AI
agents and AI-assisted development tools"*, que atribuição ou reduzir a
frequência não constituem permissão, e que não há exceções — com blacklist de
servidor para quem insiste.

Então o corpus é seu. Aponte a ferramenta para decks que você tem o direito de
usar. O motor funciona com qualquer corpus; o que falta é um conjunto de
listas de torneio que possa ser redistribuído, e isso não é um problema de
código.

### Levando para o site

O CLI exporta a tabela e o grafo do site a consome:

```bash
ygo sinergia ./meus-decks --exportar web/public/sinergia.json --rotulo "meus decks, dez/2026"
```

Os pares medidos entram no grafo como traços **tracejados e sem seta**, numa
cor que não é de nenhum papel nem de nenhum tipo de acesso. Sem seta porque
co-ocorrência não tem direção; tracejados para que ninguém confunda "foi lido
no texto da carta" com "foi contado em decks" — a diferença importa, e a
legenda não deveria ser necessária para percebê-la.

Abaixo do grafo aparece a procedência: quantos pares daquele deck foram
medidos, em quantos decks, com que corte. Uma tabela de 8 decks e uma de
8 000 não podem parecer a mesma coisa na tela.

No código elas ficam em `DeckGraph.measured`, e **não** em `edges`. As
arestas respondem "dá para chegar nesta carta a partir daquela", e são o que
alimenta profundidade a partir dos starters, hubs e alcance do extra deck.
Co-ocorrência não diz nada sobre acesso. Misturadas, um par medido viraria
caminho inexistente e toda métrica de alcance passaria a mentir — em
silêncio, que é o pior jeito.

**O repositório não traz tabela nenhuma**, e `web/public/sinergia.json` está
no `.gitignore`. Sem o arquivo o site é exatamente o que sempre foi; com ele,
ganha a camada. Quem gerar a sua e quiser publicar, tire a linha do
`.gitignore`.

### O que isso não prova

Co-ocorrência não é causa. Duas cartas podem andar juntas por fazerem parte do
mesmo pacote pré-montado, sem interagirem entre si. O número diz que elas
andam juntas e com que confiança; dizer *por quê* continua sendo com você.

## Cartas que não estão no deck

Por padrão o otimizador só rearranja o que já está lá: ajusta ratios, não
muda a lista. Com um pool ele passa a considerar cartas de fora.

```bash
ygo optimize deck.ydk --pool minhas-cartas.txt
ygo optimize deck.ydk --com-side
```

O arquivo de pool é um passcode ou nome em inglês por linha, `#` comenta —
o mesmo formato das correções de papel, sem o `= papel`. Uma chave que não
resolve é erro, não aviso: um pool pela metade produz uma resposta plausível
e errada, e você não teria como saber que faltou gente na disputa.

As trocas que trazem carta de fora vêm marcadas `(de fora)`, porque a
diferença entre "mexi num ratio" e "você precisa comprar esta carta" muda o
que a sugestão custa.

O limite de cópias continua valendo e conta **main, side e extra somados** —
três cópias no side significam zero disponíveis para o main. Quando é isso
que trava a busca, o motivo da parada diz.

### O bug que isto destapou

`--com-side` já existia e já estava quebrado, de um jeito que não aparecia.

Os grupos eram montados só com as cartas do main. Uma condição conta
`mão ∩ grupo`, então carta fora de todo grupo vale zero — e em
`min compra garnet`, zero é a nota máxima. Qualquer carta de fora parecia
perfeita, por ser invisível.

Dá para ver o efeito trocando um garnet por outro. Com o bug:

```
-1 Blue-Eyes White Dragon  ->  +1 Red-Eyes Black Dragon  (de fora)
   compra garnet   33.89% -> 23.81%  (-10.08 pp)
```

Duas cartas mortas, e a ferramenta anuncia dez pontos de melhora. Não é uma
falha que deixa a resposta pior: é uma falha que **inventa** uma resposta
boa, com toda a confiança. Hoje `groups_from_roles_with_pool` classifica
também as candidatas, e a mesma troca é corretamente recusada.

O site tinha o mesmo caminho pelo "incluir side deck", e foi corrigido
junto. O site não ganhou interface de pool por arquivo: o caminho dele é o
side deck.

## O grafo de dependências

O site desenha quem dá acesso a quem: a seta vai de quem busca, invoca, manda
ao cemitério ou serve de material para a carta alcançada. O tamanho do nó é o
grau de saída, então os motores do deck saltam à vista antes de qualquer
leitura; a cor é o papel, a mesma da tabela de odds.

O que torna isso utilizável não é o desenho, é o **corte por confiança**. A
inferência é textual e pontua de 0.4 (alvo genérico, "adicione 1 monstro do
Deck à sua mão") a 0.8 (nome próprio no texto da carta). Um deck real de 39
cartas distintas gera **158 arestas**, e desenhar todas produz um novelo que
não responde pergunta nenhuma — só 61 passam de 0.6. O filtro vem ligado em
0.6 e é ajustável.

Clicar numa carta apaga tudo que não for vizinho dela, e o painel lista o
porquê de cada ligação, no texto que gerou a inferência. O painel também
destaca duas coisas que valem uma revisão de lista: cartas **sem nenhuma
ligação** e cartas do **extra deck que o main não alcança**.

Duas decisões de implementação que não são óbvias:

- O zoom pela roda do mouse fica **desligado**. O quadro tem 600px de altura no
  meio de uma página que rola; com a roda capturada pelo canvas, quem chega no
  grafo rolando fica preso nele. O zoom vai em botões, e arrastar continua
  deslocando.
- O Cytoscape entra por **import dinâmico**. Ele sozinho leva o bundle de 62 kB
  para 514 kB, e o grafo só existe depois de uma análise — cobrar isso de quem
  abriu a página e não colou nada seria desperdício. Com o code splitting, a
  entrada fica em 75 kB e os 440 kB do Cytoscape só descem quando há grafo.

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
git clone https://github.com/NatanMkz/analisador-deck
cd analisador-deck
cargo build --release
```

```bash
# analise completa
cargo run -p ygo-cli -- analyze exemplos/blue-eyes.ydk

# mais iteracoes, ou saida JSON para outra ferramenta consumir
cargo run -p ygo-cli -- analyze exemplos/blue-eyes.ydk --iterations 500000 --json

# corrigindo a classificacao da heuristica
cargo run -p ygo-cli -- analyze exemplos/blue-eyes.ydk --papeis exemplos/papeis-exemplo.txt

# de que o deck morre
cargo run -p ygo-cli -- vuln exemplos/blue-eyes.ydk

# trocas que melhoram a consistencia
cargo run -p ygo-cli -- optimize exemplos/blue-eyes.ydk --rapido

# a mesma analise com outra definicao de "mao jogavel", na DSL
cargo run -p ygo-cli -- vuln exemplos/blue-eyes.ydk --combo "starter >= 1 and consistency >= 1"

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

Tudo abaixo tem teste e foi verificado rodando, não só compilando.

**Núcleo (`ygo-core`), 300 testes:**

- Parser e serializador de `.ydk`, ida e volta preservando o deck, erro com
  número da linha, tolerância a CRLF e comentários.
- Importação de decklist nos três formatos com detecção automática, incluindo a
  reclassificação de zonas quando os cabeçalhos da origem contradizem a base.
  O `.ydk` e o JSON do Tabletop Simulator do mesmo deck produzem saídas
  idênticas byte a byte — há verificação cruzada com um deck real.
- Hipergeométrica completa: `exactly`, `at_least`, `at_most`, esperança.
- Monte Carlo sobre a AST de condições, paralelo e determinístico por semente,
  com intervalo de confiança. Há teste conferindo a convergência para o valor
  exato da hipergeométrica.
- `dsl`: parser de `(starter >= 1 AND brick <= 2) OR consistency >= 1` para a
  AST, escrito à mão, com mensagens de erro posicionais e ida e volta exata.
- `graph`: grafo de dependências com métricas (hubs, isolados, componentes,
  profundidade a partir dos starters, alcance do extra deck).
- `vulnerability`: ponto único de falha, vulnerabilidade a Ash/Droll/Nibiru/
  Imperm e disputa de Normal Summon.
- `optimizer`: busca local sobre trocas de uma cópia, com margem de erro para
  não perseguir ruído de Monte Carlo.
- `diff`: comparação entre listas e validação de legalidade com relatório
  completo, em vez de parar no primeiro erro.
- `overrides`: correção manual da classificação, com erro apontando a linha e
  aviso para entrada que não casou com nenhuma carta.
- `casos`: regressão da heurística a partir das correções manuais; fixa a
  resposta atual em vez de exigir acerto, para a suíte poder crescer.
- `cooccurrence`: sinergia medida num corpus de decks, com teste exato de
  Fisher e correção de multiplicidade. **Só no CLI**: o site não tem corpus, e
  a interface certa para isso seria consumir uma tabela já calculada, não
  pedir que alguém arraste 300 arquivos para o navegador.

O site também desenha o deck com as imagens das cartas; de onde elas vêm
está em [O deck como ele é olhado](#o-deck-como-ele-é-olhado).

**Dados (`ygo-data`), 17 testes:** cliente da YGOPRODeck com cache em disco,
modo offline, resolução de artes alternativas e degradação graciosa quando o
cache está corrompido.

**CLI (`ygo-cli`):** `analyze`, `hand`, `odds`, `validate` e `diff`.

**Ponte WASM (`ygo-wasm`), 31 testes:** tipos TypeScript gerados a partir dos
structs Rust via `tsify` — nenhuma interface é mantida nas duas linguagens.

**Site (`web/`):** Svelte 5 + Vite, com o WASM rodando num Web Worker. Cem mil
mãos simuladas em cerca de 160 ms no navegador, sem backend.

### O que ainda incomoda

**A classificação de cartas é heurística, e erra.** Não existe base de dados
que diga "isto é um starter" — isso vive no conhecimento tácito dos jogadores.
O que existe é o texto da carta, e os padrões de redação da Konami são
consistentes o bastante para tirar proveito.

A bateria de regressão tem 51 cartas reais, com texto buscado da API, e acerta
as 51. Mas isso é uma amostra escolhida a dedo: é prova de que os casos
conhecidos não regridem, **não** uma estimativa de acurácia em deck aleatório.
Casos que seguem errados estão documentados no módulo — entre eles `Jet
Synchron`, cujo texto de busca é idêntico ao de um buscador imediato embora só
dispare como material de Synchro.

Por isso toda classificação carrega `confidence` e as razões que a produziram,
e tanto o CLI quanto o site mostram a seção de baixa confiança: a ferramenta
aponta onde ela mesma não confia, em vez de dar um número redondo e torcer para
ninguém conferir. O override manual por arquivo ainda não existe.

**Outras lacunas:** o grafo de dependências e a análise de vulnerabilidade
existem no núcleo mas ainda não estão ligados ao CLI nem ao site; e a
vulnerabilidade a handtraps é uma aproximação declarada, não simulação de
regras — sem motor de regras não dá para contar invocações especiais, então
Nibiru é medida por proxy.

---

## Roadmap

1. Um corpus de listas de torneio que possa ser redistribuído. O motor de
   co-ocorrência já existe; o que falta é fonte, não código.
2. Suporte a Master Duel e a formatos antigos (banlists separadas).
3. Interface de pool no site. Hoje o caminho dele é o side deck; o pool por
   arquivo só existe no CLI.
4. Mais casos de papel. Dois são uma demonstração, não uma amostra.

---

## Licença

MIT. Veja [LICENSE](LICENSE).

Yu-Gi-Oh! é marca registrada da Konami. Este é um projeto de fã, sem qualquer
vínculo com a Konami, e os dados de cartas vêm da API pública da YGOPRODeck.
