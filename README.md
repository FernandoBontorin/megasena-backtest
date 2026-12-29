# megasena-backtest
Back test your strategy to win megasena (is the largest Brazilian lottery)

## Introduction
Todo

## RoadMap
- [x] Download the latest zip file that contains all megasena lottery runs
- [x] Unzip megasena file
- [x] Clean up htm data 
- [x] Read htm as Spark DataFrame
- [x] Create api to integrate against anyone strategy
- [ ] Create example of strategy (WORK IN PROGRESS) 
- [ ] Introduction documentation

## Contributions
- Used https://github.com/dbalduini/scala-zip for zip logic

## Dados
`dados/megasena.csv` traz todos os concursos (número, data, local, cidade, UF, seis dezenas em ordem crescente e evento). Para atualizar:

    python3 scripts/coletar_megasena.py dados/megasena.csv

A cidade está vazia em 89 concursos de 1996 a 2000, porque a fonte não a informa.
