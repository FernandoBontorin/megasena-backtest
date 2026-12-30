# megasena-backtest

Ferramentas para testar estratégias contra todos os concursos já sorteados da Mega-Sena.

| Pasta | O que é |
|---|---|
| `web/` | App de navegador: estratégias, backtest e custo do bilhete |
| `buscador/` | App em Rust que procura e classifica seeds |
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

Precisa do [Rust](https://rustup.rs) 1.89 ou mais novo. Na raiz do projeto:

```
cargo build --release --manifest-path buscador/Cargo.toml
./buscador/target/release/buscador
```

O programa roda até você fechar (Ctrl+C) e retoma de onde parou na próxima vez.

### Como funciona

- `seed + concurso + posição` sempre devolve a mesma dezena. Cada par de seed e concurso embaralha as
  dezenas de 1 a 60 em 60 posições.
- Para cada seed, o programa acha as 6 posições que mais caíram em dezenas sorteadas. Elas são as mesmas
  em todos os concursos e formam o bilhete.
- Só contam acertos nessas posições fixas. Qualquer uma das 6 dezenas sorteadas vale.
- A melhor seed é a que soma mais dezenas acertadas. O desempate é a maior sequência: quantos concursos
  seguidos uma mesma posição acertou. Acertos que pulam de uma posição para outra não formam sequência.
- São salvas as seeds em que uma mesma posição acertou 6 concursos seguidos ou mais. As outras são
  descartadas. As 100 melhores ficam sempre no ranking.

### Comandos

| Comando | O que faz |
|---|---|
| `buscador` | Busca sem parar |
| `buscador ranking` | Lista as melhores seeds |
| `buscador ver SEED` | Mostra os acertos de cada posição, os últimos concursos e o próximo bilhete |
| `buscador numero SEED CONCURSO POSICAO` | Devolve a dezena daquela posição |
| `buscador --ajuda` | Lista todas as opções |

Opções principais:

- `--sequencia 5` exige menos concursos seguidos para salvar a seed. Passam cerca de 22% delas, contra 3%
  com o padrão, 6, e o arquivo cresce na mesma proporção.
- `--dezenas 7` usa bilhetes maiores, até 20.
- `--reserva 300` deixa os últimos 300 concursos fora da busca e mostra o acerto neles. É o teste honesto
  de uma seed.
- `--threads 4` limita o uso do processador.

Cada pasta de progresso vale para uma configuração. Para usar outra, passe `--pasta outro-nome`.

O progresso fica em `dados-seeds/`, fora do Git: `estado.json` (retomada e ranking) e `resultados.csv`
(uma linha por seed salva).

## Atualizar os concursos

```
python scripts/coletar_megasena.py dados/megasena.csv
python scripts/csv_para_json.py
```

A coleta precisa de internet. Com concursos novos, o buscador recalcula o ranking e continua. As linhas
antigas de `resultados.csv` mantêm a nota da época, indicada na coluna `ate_concurso`.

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

- **2.0.0**: nota das seeds por posição fixa (`--sequencia` no lugar de `--minimo`) e mistura de critérios na app web.
- **1.0.0**: app web, buscador de seeds e concursos em JSON.

O projeto original em Scala e Spark está no histórico do Git, até o commit `d52f040`.

## Licença

[Apache 2.0](LICENSE)
