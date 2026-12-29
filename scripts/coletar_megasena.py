#!/usr/bin/env python3
"""Coleta o histórico da Mega-Sena e grava um CSV validado (só biblioteca padrão).

Uso: python3 scripts/coletar_megasena.py SAIDA.csv [--cache cache.json]

Base: API comunitária (todos os concursos em uma chamada). Concursos ausentes
ou com falha de validação são buscados na API oficial da Caixa.
"""
import argparse
import csv
import json
import os
import re
import sys
import time
import urllib.request
from datetime import date, datetime

COMUNITARIA = "https://loteriascaixa-api.herokuapp.com/api/megasena"
CAIXA = "https://servicebus2.caixa.gov.br/portaldeloterias/api/megasena"
CAMPOS = ["concurso", "data", "local", "cidade", "uf",
          "n1", "n2", "n3", "n4", "n5", "n6", "evento"]
# Especiais que não são Mega da Virada, por data.
OUTROS_EVENTOS = {date(2026, 5, 24): "Mega-Sena 30 Anos"}
GRAFIAS = {"CAINHÃO": "CAMINHÃO", "ESTUDIO": "ESTÚDIO", "AUDITORIO": "AUDITÓRIO"}


def baixar(url, tentativas=4):
    for i in range(tentativas):
        try:
            req = urllib.request.Request(url, headers={
                "User-Agent": "Mozilla/5.0", "Accept": "application/json"})
            with urllib.request.urlopen(req, timeout=90) as r:
                return json.load(r)
        except Exception:
            if i == tentativas - 1:
                raise
            time.sleep(2 ** i)


def limpar(texto):
    texto = re.sub(r"\s+", " ", texto or "").strip(" .,").upper()
    for errado, certo in GRAFIAS.items():
        texto = texto.replace(errado, certo)
    return texto


def separar_cidade(texto):
    """'IMBITUVA, PR, PR' -> ('IMBITUVA', 'PR')"""
    partes = [p for p in (limpar(p) for p in (texto or "").split(",")) if p]
    return (partes[0], partes[-1]) if len(partes) > 1 else ("".join(partes), "")


def separar_local(texto):
    """'ESPAÇO DA SORTE em SÃO PAULO, SP' -> (local, cidade, uf)"""
    local, _, cidade = (texto or "").partition(" em ")
    return (limpar(local), *separar_cidade(cidade))


def evento(d):
    # A Virada existe desde 2009, em 31/12. Desde a edição de 2025 o sorteio
    # acontece em 01/01 do ano seguinte.
    if (d.year >= 2009 and (d.month, d.day) == (12, 31)) or \
            (d.year >= 2026 and (d.month, d.day) == (1, 1)):
        return "Mega da Virada"
    return OUTROS_EVENTOS.get(d, "")


def linha(numero, data, local, cidade, uf, dezenas):
    d = datetime.strptime(data, "%d/%m/%Y").date()
    return dict(zip(CAMPOS, [int(numero), d.isoformat(), local, cidade, uf,
                             *sorted(int(x) for x in dezenas), evento(d)]))


def da_comunitaria(j):
    return linha(j["concurso"], j["data"], *separar_local(j["local"]), j["dezenas"])


def da_caixa(j):
    return linha(j["numero"], j["dataApuracao"], limpar(j.get("localSorteio")),
                 *separar_cidade(j.get("nomeMunicipioUFSorteio")), j["listaDezenas"])


def numeros(r):
    return [r[f"n{i}"] for i in range(1, 7)]


def valida(r):
    n = numeros(r)
    return len(set(n)) == 6 and all(1 <= x <= 60 for x in n)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("saida")
    p.add_argument("--cache", help="guarda ou reutiliza a resposta bruta")
    a = p.parse_args()
    if a.cache and os.path.exists(a.cache):
        with open(a.cache, encoding="utf-8") as f:
            bruto = json.load(f)
    else:
        bruto = baixar(COMUNITARIA)
        if a.cache:
            with open(a.cache, "w", encoding="utf-8") as f:
                json.dump(bruto, f, ensure_ascii=False)

    regs = {}
    for j in bruto:
        try:
            r = da_comunitaria(j)
            if valida(r):
                regs[r["concurso"]] = r
        except (KeyError, TypeError, ValueError):
            pass  # será buscado na Caixa abaixo
    ultimo = max(regs)
    try:
        ultimo = max(ultimo, int(baixar(CAIXA)["numero"]))
    except Exception as e:
        print(f"AVISO: Caixa indisponível para conferir o último concurso: {e}", file=sys.stderr)
    for n in range(1, ultimo + 1):
        if n not in regs:
            r = da_caixa(baixar(f"{CAIXA}/{n}"))
            if not valida(r):
                sys.exit(f"Concurso {n} inválido também na Caixa")
            regs[n] = r
            time.sleep(0.2)

    linhas = [regs[n] for n in sorted(regs)]
    with open(a.saida, "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, CAMPOS, lineterminator="\n")
        w.writeheader()
        w.writerows(linhas)

    fora = [y["concurso"] for x, y in zip(linhas, linhas[1:]) if y["data"] < x["data"]]
    print(f"{len(linhas)} concursos, 1 a {ultimo}; "
          f"{linhas[0]['data']} a {linhas[-1]['data']}")
    print(f"sem cidade: {[r['concurso'] for r in linhas if not r['cidade']]}")
    print(f"datas fora de ordem: {fora}")
    for r in linhas:
        if r["evento"]:
            print(r["evento"], r["concurso"], r["data"], numeros(r))


if __name__ == "__main__":
    main()
