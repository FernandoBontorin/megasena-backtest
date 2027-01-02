# megasena-backtest

Ferramentas para testar estratégias contra todos os concursos já sorteados da Mega-Sena.

| Pasta | O que é |
|---|---|
| `web/` | App de navegador: estratégias, backtest e custo do bilhete |
| `buscador/` | App em Rust que procura e classifica seeds, com janela e linha de comando |
| `assets/` | Concursos em JSON, usados pelos dois apps |
| `dados/` | Concursos em CSV, a fonte do JSON |
| `scripts/` | Coleta dos concursos e conversão para JSON |

> Os sorteios são independentes e aleatórios. Um bom resultado no passado, de estratégia ou de seed,
> não aumenta a chance de acerto no próximo concurso.

## App web

Abra `web/index.html` com dois cliques. Não precisa instalar nada nem de servidor ou internet.

1. Escolha uma estratégia. O volante marca o bilhete para o próximo concurso.
2. Use **+** e **−** para mudar o número de dezenas (6 a 20) e ver o preço.
3. Filtre os concursos testados e o histórico que a estratégia usa.
4. Compare o resultado com o que um bilhete ao acaso faria.

Em **Misturar critérios**, monte o bilhete por partes, como 3 dezenas das mais sorteadas e 3 das menos
sorteadas. Cada parte tem sua quantidade, seu critério, um filtro (pares, ímpares, 01 a 30 ou 31 a 60) e o
histórico que usa. O bilhete nunca repete dezena.

Clique em uma dezena para montar seu próprio jogo. Em **Escrever a minha**, você testa uma estratégia
em JavaScript. A função recebe `anteriores`, `proximo` e `opcoes`, e devolve uma lista de dezenas:

```js
// As dezenas do último concurso, completadas em ordem crescente
const jogo = new Set(anteriores[anteriores.length - 1].dezenas);
for (let d = 1; jogo.size < opcoes.dezenas; d++) jogo.add(d);
return [...jogo];
```

Para apostar no concurso N, a estratégia só conhece os concursos de 1 a N-1. Isso vale para todas, inclusive
as escritas em JavaScript.

Preços: R$ 6,00 por combinação de seis dezenas (Caixa, dezembro de 2026). Para mudar, edite `PRECO_BASE`
em `web/motor.js`.

## Buscador de seeds

O programa pronto fica em `dist/megasena-backtest-buscador-vX.Y.Z/`, uma pasta por versão, fora do Git. Abra
`buscador-janela.exe` dentro dela. Para criar a pasta da versão atual, veja [Pacote para distribuir](#pacote-para-distribuir).

Para só compilar, você precisa do [Rust](https://rustup.rs) 1.89 ou mais novo. Na raiz do projeto:

```
cargo build --release --manifest-path buscador/Cargo.toml
```

A compilação cria dois programas em `buscador/target/release/`. Os dois usam a mesma busca e o mesmo
progresso, um de cada vez.

### Janela (Windows)

Abra `buscador-janela.exe` com dois cliques. A busca começa sozinha.

- **Parar** salva o progresso e libera o computador. **Continuar** retoma do mesmo ponto.
- Em **Placa de vídeo** e **Processador**, escolha quanto de cada um a busca usa. Os dois trabalham juntos, e
  você pode desligar um deles. Para jogar ou trabalhar, reduza os dois ou pare a busca.
- Em **−** e **+**, escolha de 6 a 20 dezenas. O bilhete usa as posições em que a seed mais acertou, e o custo
  aparece ao lado. Cada quantidade tem seu próprio ranking, sempre calculado: trocar só muda o que aparece.
- Em **Mesclar seeds**, o bilhete usa as melhores posições entre todas as seeds, cada uma da sua seed. A janela
  mostra de qual seed e posição veio cada dezena. Em **Uma seed**, todas as posições são da mesma seed.
- Em **Por prêmios**, o ranking ordena as seeds pelo que o bilhete delas teria ganho. Marque quadra, quina, sena
  ou uma combinação. Com uma faixa só, vence a seed com mais prêmios daquela faixa.
- Em **Dezenas que mais aparecem nos rankings**, há um bilhete para cada ranking de seeds (prêmios e dezenas
  acertadas) e um com os dois unidos. Entram as dezenas que mais seeds do topo dão no próximo concurso. Digite
  quantas seeds de cada ranking contam, de 1 a 100. Nada é reprocessado. O tamanho segue **−** e **+**, e o de
  prêmios segue as faixas marcadas. Eles resumem coincidências do passado e não aumentam a chance.
- O ranking muda ao vivo. As seeds que acabaram de entrar piscam em azul, e a coluna **Entrou** mostra há quanto
  tempo cada uma está no ranking. O tempo não é gravado: ao reabrir, elas aparecem como "Antes de abrir".
- Clique em uma seed para ver o bilhete dela no próximo concurso e os acertos de cada posição fixa,
  concurso a concurso.
- Em **Posição por posição**, a fileira do concurso fica colorida quando o bilhete fez quadra, quina ou sena, com o
  número de acertos no topo. Uma dezena gerada por duas posições conta um acerto só.
- Abaixo da grade, uma tabela compara os acertos dos últimos 40 concursos com os de todo o histórico: X marcados,
  porcentagem e média por concurso. Ao acaso, a porcentagem seria 10%.
- Ao fechar, o progresso é salvo.

A janela usa o WebView2, que já vem no Windows 11. Se mover o programa, leve junto a `WebView2Loader.dll` e a
pasta `assets`, com os concursos.

### Linha de comando

```
./buscador/target/release/buscador
```

O programa roda até você fechar (Ctrl+C) e retoma de onde parou na próxima vez.

### Como funciona

- `seed + concurso + posição` sempre devolve a mesma dezena. Cada par de seed e concurso escolhe um de 128
  embaralhamentos fixos das dezenas de 1 a 60 e o gira de 0 a 59 posições.
- Para cada seed, o programa acha as posições que mais caíram em dezenas sorteadas: 6 para um bilhete de 6
  dezenas, 15 para um de 15. Elas são as mesmas em todos os concursos e formam o bilhete.
- Só contam acertos nessas posições fixas. Qualquer uma das 6 dezenas sorteadas vale.
- A melhor seed é a que soma mais dezenas acertadas. O desempate é a maior sequência: quantos concursos
  seguidos uma mesma posição acertou. Acertos que pulam de uma posição para outra não formam sequência.
- A busca mantém as 100 melhores seeds para cada quantidade de dezenas.
- No ranking por prêmios, o bilhete usa essas mesmas posições. Um bilhete com mais de 6 dezenas são várias
  apostas: 4 acertos com 9 dezenas valem 10 quadras. Cada prêmio vale a mediana paga por ganhador em 287 concursos
  comuns, de 04/01/2025 a 15/12/2026: quadra R$ 961,14, quina R$ 43.932,93 e sena R$ 47.918.887,56.
- Cada seed avaliada conta em todos os rankings de uma vez, seja qual for a tela aberta: dezenas acertadas e todas as
  combinações de prêmios, de 6 a 20 dezenas, e as posições do bilhete mesclado.
- Em uma busca de versão anterior à 3.5, as seeds antigas são revistas para completar os rankings que faltavam. Três
  quartos do trabalho vão para a revisão e o resto para seeds novas. A janela mostra quanto falta.
- Para o bilhete mesclado, ela também mantém as 100 posições que mais acertaram, contando cada par de seed e
  posição sozinho. O bilhete desce por esse ranking com a dezena que cada par gera no próximo concurso. Se a
  dezena já entrou, vale a do par seguinte.
- Também são salvas em arquivo as seeds em que uma das 6 melhores posições acertou 10 concursos seguidos ou
  mais. As outras são descartadas.

### Velocidade

Medida com 3.099 concursos em um Ryzen 5 5600 e uma RTX 2070, com um jogo aberto ao mesmo tempo:

| Versão | Seeds por segundo |
|---|---|
| 2.1.0, 11 núcleos | 15 mil |
| 3.0.0, 11 núcleos | 600 mil |
| 3.0.0, placa de vídeo a 100% e 6 núcleos | 12 a 17 milhões |

Só a placa, a 100% e sem outros programas:

| Versão | Seeds por segundo |
|---|---|
| 3.2.0 | 29 milhões |
| 3.3.0 | 31 milhões |
| 3.3.0, contando prêmios de uma quantidade de dezenas | 15 milhões |
| 3.5.0, com todos os rankings de 6 a 20 dezenas | 11 milhões |
| 3.6.0, o mesmo em uma g6e.xlarge da AWS (média de 40 minutos) | 53 milhões |

O histórico inteiro fica na memória, em uma tabela pronta: avaliar um concurso é uma leitura e um giro de
bits, e as 60 posições são contadas juntas. Os detalhes estão no começo de `buscador/src/motor.rs`.

A placa de vídeo é usada por OpenCL, que vem no driver da NVIDIA, da AMD e da Intel. Ao abrir, o programa
compara um lote da placa com o do processador. Sem placa, ou se algo falhar, a busca segue só no processador,
com o mesmo resultado. O cálculo no processador usa AVX2 quando existe. O tamanho de cada execução na placa
acompanha a velocidade dela.

### Comandos

| Comando | O que faz |
|---|---|
| `buscador` | Busca sem parar |
| `buscador ranking` | Lista as melhores seeds |
| `buscador mesclado` | Mostra o bilhete com as melhores posições de todas as seeds |
| `buscador ver SEED` | Mostra os acertos de cada posição, os últimos concursos e o próximo bilhete |
| `buscador numero SEED CONCURSO POSICAO` | Devolve a dezena daquela posição |
| `buscador faixas` | Mostra as faixas de seeds de outras máquinas e o que já chegou |
| `buscador unir` | Une os resultados que chegaram, com a busca fechada |
| `buscador --ajuda` | Lista todas as opções |

Opções principais:

- `--gpu 50` usa metade da placa de vídeo, e `--gpu 0` a desliga. `--threads 4` usa 4 núcleos do processador, e
  `--threads 0` deixa só a placa.
- `--dezenas 15` mostra o ranking e os bilhetes de 15 dezenas, com o custo.
- `--premio quadra,quina` ordena pelos prêmios dessas faixas. `--premio nao` volta às dezenas acertadas.
- `--sequencia 9` exige menos concursos seguidos para salvar a seed. O padrão é 10, que salva cerca de 4 a
  cada milhão. Cada número a menos multiplica o arquivo por cerca de 10: com 6, seriam centenas de GB por dia.
- `--reserva 300` deixa os últimos 300 concursos fora da busca e mostra o acerto neles. É o teste honesto
  de uma seed.

O programa lembra as opções `--gpu`, `--threads`, `--dezenas` e `--premio`. Já `--sequencia` e `--reserva` definem
a busca, e cada pasta de progresso vale para uma combinação. Para usar outra, passe `--pasta outro-nome`.

O progresso fica em `dados-seeds-v3/`, fora do Git: `estado.json` (retomada e rankings) e `resultados.csv` (uma
linha por seed salva). Ele é gravado a cada 3 segundos. Se o programa cair, só esse trecho é refeito.

O programa usa a pasta `dados-seeds-v3` mais perto dele, subindo a partir de onde está. Por isso, toda versão em
`dist/` continua a busca que está na raiz do projeto. Se não houver nenhuma, ele cria uma ao lado de `assets`.

### Pacote para distribuir

```
python scripts/montar_dist.py
```

O script compila e cria `dist/megasena-backtest-buscador-vX.Y.Z/` e um `.zip` igual, pronto para enviar. O pacote
tem os dois programas, os concursos, um `LEIA-ME.txt` e as licenças. O progresso da busca não vai junto. Rode a cada
versão nova, e também depois de atualizar os concursos, para eles entrarem no pacote.

Ele também cria o `.tar.gz` para Linux, usado na AWS, se houver o alvo e o ligador:

```
rustup target add x86_64-unknown-linux-gnu
python -m pip install ziglang
```

### Máquinas da AWS

O computador principal coordena, e máquinas alugadas com placa de vídeo avaliam outras seeds. Funciona assim:

1. O computador principal busca a partir da seed 0. Cada máquina recebe uma **faixa** numerada de 5 trilhões de
   seeds, a partir da seed 1.000.000.000.000.000. As faixas nunca se cruzam.
2. A cada 2 minutos, a máquina envia o progresso dela para um armazenamento privado (S3). O computador principal
   copia para `dados-seeds-v3/receber/faixa-N`.
3. A busca aberta encontra a cópia em até 10 segundos e une todos os rankings. Cada lista guarda as 100 melhores, e
   as 100 melhores de tudo estão sempre entre as 100 melhores de cada faixa: o resultado é o de uma busca única.
4. O progresso guarda até onde cada faixa foi unida. Uma cópia mais nova só acrescenta a diferença, e a mesma cópia
   não conta duas vezes. As faixas não precisam ir até o fim.

**Preparar, uma vez só.** Com um administrador da conta, crie no CloudFormation, em `us-east-1`, a pilha
`megasena-buscador` a partir de `aws/infra.yaml`. Isso não liga nenhuma máquina. Ative a senha e a verificação em
duas etapas do usuário `megasena-buscador`, sem criar chave de acesso.

**Rodar:**

```
aws login --profile megasena
python scripts/nuvem.py iniciar --maquinas 1 --horas 1
python scripts/nuvem.py iniciar --maquinas 1 --horas 1 --sim
python scripts/nuvem.py acompanhar
```

O primeiro `iniciar` só mostra o plano e o custo. Com `--sim`, ele liga as máquinas, que **são cobradas por hora**.
Custos acima de `--teto` (padrão US$ 5) são recusados. `nuvem.py encerrar` encerra tudo.

A janela mostra quantas máquinas estão ligadas, a faixa, o avanço e a velocidade média de cada uma, e a soma com este
computador. Os dados chegam enquanto o `acompanhar` estiver rodando.

O pedaço que sobra de uma faixa interrompida não é retomado: a próxima máquina recebe um número novo. Uma seed não é
melhor que outra, então a lacuna não faz falta. A busca principal para antes da primeira faixa.

**Segurança:**

- As máquinas não têm porta aberta, IP público nem rota para a internet. Nada muda no roteador de casa.
- Elas só leem o programa e gravam resultados no armazenamento do projeto. Não guardam senha nenhuma.
- O usuário só liga os tipos de máquina previstos e só encerra as deste projeto.
- Os parâmetros só passam como números no formato esperado, e o programa é conferido por SHA-256 antes de rodar.
- Os resultados são dados, nunca comandos: as seeds precisam ser da faixa, e as notas são recalculadas aqui.
- Cada máquina se desliga sozinha ao acabar o tempo, e desligada ela deixa de existir. Se isso falhar, uma função
  da AWS a encerra em até 35 minutos depois do limite.

## Atualizar os concursos

```
python scripts/atualizar_concursos.py
```

Depois, feche e abra o buscador. O comando precisa de internet. Ele confere que nenhum concurso antigo mudou e atualiza
`dados/`, `assets/` e os programas em `dist/`. Se passarem vários sorteios, um comando só traz todos.

Nada recomeça:

- As seeds dos rankings são recalculadas com todos os concursos, então a comparação entre elas continua justa. Uma
  seed sai do ranking por prêmios se as melhores posições dela mudarem e ela deixar de ter prêmio.
- As próximas seeds já são avaliadas com os concursos novos.
- As seeds descartadas não ficam guardadas. Alguma que estava logo abaixo do corte poderia entrar agora, e só refazer a
  busca a encontraria. Em um teste com 1 bilhão de seeds e um concurso novo, cerca de 95 das 100 seeds de cada ranking
  por dezenas acertadas e 92 das por prêmios eram as mesmas de uma busca refeita. As 10 primeiras por dezenas
  acertadas eram todas iguais. A diferença cresce um pouco a cada concurso.
- As linhas antigas de `resultados.csv` mantêm a nota da época, indicada na coluna `ate_concurso`.
A cidade está vazia em 89 concursos de 1996 a 2000, porque a fonte não a informa.

## Testes

```
node --test web/motor.test.js
cargo test --manifest-path buscador/Cargo.toml
```

## Versões

As releases são tags `vMAIOR.MENOR.CORREÇÃO`, no padrão do [Versionamento Semântico](https://semver.org/lang/pt-BR/).
Se a fórmula ou a nota das seeds mudar, a versão MAIOR sobe, porque o progresso salvo deixa de valer. O
buscador recusa uma pasta de outra versão sem apagar nada.

- **3.9.0**: escolha de quantas seeds de cada ranking contam nos bilhetes das dezenas que mais aparecem, que não usam
  mais o ranking mesclado.
- **3.8.0**: bilhetes com as dezenas que mais aparecem em cada ranking e nos três unidos.
- **3.7.0**: máquinas da AWS na janela, com a faixa, o avanço e a velocidade média de cada uma.
- **3.6.0**: faixas de seeds para outras máquinas, com a união dos resultados no computador principal; buscador para
  Linux; e infraestrutura para rodar na AWS. Depois de unir faixas, não volte a uma versão anterior com o mesmo
  progresso: ela não conhece as faixas unidas.
- **3.5.0**: todos os rankings de 6 a 20 dezenas calculados ao mesmo tempo, sem depender da tela aberta; pacote para
  distribuir em `dist/`; e a busca não para mais quando outro programa lê o progresso durante a gravação. Uma busca
  anterior continua, e as seeds antigas são revistas.
- **3.4.0**: acertos dos últimos concursos e de todo o histórico, lado a lado.
- **3.3.0**: ranking por prêmios (quadra, quina, sena ou combinações), tempo desde que cada seed entrou no ranking e
  busca cerca de 8% mais rápida na placa. Uma busca anterior continua de onde parou.
- **3.2.0**: quadras, quinas e senas marcadas na visualização dos concursos.
- **3.1.0**: bilhete mesclado, com as melhores posições de todas as seeds. Uma busca da 3.0.0 continua de onde
  parou. As seeds que ela já avaliou são revistas para o novo ranking, junto com as novas.
- **3.0.0**: busca na placa de vídeo e no processador ao mesmo tempo, com controle do uso de cada um; quantidade
  de dezenas e custo do bilhete na janela. A fórmula das seeds mudou, e a busca recomeça em `dados-seeds-v3/`. A
  pasta `dados-seeds/`, das versões anteriores, não é mais usada e pode ser apagada.
- **2.1.0**: janela do buscador, com ranking ao vivo, Parar e Continuar.
- **2.0.0**: nota das seeds por posição fixa (`--sequencia` no lugar de `--minimo`) e mistura de critérios na app web.
- **1.0.0**: app web, buscador de seeds e concursos em JSON.

O projeto original em Scala e Spark está no histórico do Git, até o commit `d52f040`.

## Licença

[Apache 2.0](LICENSE)
