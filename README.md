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

Clique em uma dezena para montar seu próprio jogo. Em **Escrever a minha**, você testa uma estratégia
em JavaScript. A função recebe `anteriores`, `proximo` e `opcoes`, e devolve uma lista de dezenas:

```js
// As dezenas do último concurso, completadas em ordem crescente
const jogo = new Set(anteriores[anteriores.length - 1].dezenas);
for (let d = 1; jogo.size < opcoes.dezenas; d++) jogo.add(d);
return [...jogo];
```

A estratégia nunca vê o resultado do concurso em que está apostando.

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
- A melhor seed é a que soma mais dezenas acertadas. O desempate é a maior sequência de concursos
  seguidos com acerto e, depois, o melhor concurso.
- São salvas as seeds que fizeram pelo menos uma quina em algum concurso. As outras são descartadas. As 100
  melhores ficam sempre no ranking, mesmo sem quina.

### Comandos

| Comando | O que faz |
|---|---|
| `buscador` | Busca sem parar |
| `buscador ranking` | Lista as melhores seeds |
| `buscador ver SEED` | Mostra posições, notas, últimos concursos e o próximo bilhete |
| `buscador numero SEED CONCURSO POSICAO` | Devolve a dezena daquela posição |
| `buscador --ajuda` | Lista todas as opções |

Opções principais:

- `--minimo 4` salva também as seeds com quadra. Cerca de 86% das seeds passam, e o arquivo cresce
  dezenas de GB por dia. Com o padrão, 5, passam cerca de 3%.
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
Se a fórmula das seeds mudar, a versão MAIOR sobe, porque as seeds salvas deixam de valer.

O projeto original em Scala e Spark está no histórico do Git, até o commit `d52f040`.

## Licença

[Apache 2.0](LICENSE)
