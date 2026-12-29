#!/usr/bin/env python3
"""Converte dados/megasena.csv em assets/megasena.json (só biblioteca padrão).

Uso: python scripts/csv_para_json.py

Também grava assets/megasena.js com o mesmo conteúdo. O navegador bloqueia a
leitura de .json em páginas abertas com dois cliques (file://), mas aceita um
<script>, então é esse arquivo que a página web carrega.
"""
import csv
import json
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
ORIGEM = RAIZ / "dados" / "megasena.csv"
DESTINO = RAIZ / "assets"


def converter(linha):
    dezenas = sorted(int(linha["n%d" % i]) for i in range(1, 7))
    if len(set(dezenas)) != 6 or dezenas[0] < 1 or dezenas[-1] > 60:
        raise ValueError("Concurso %s com dezenas inválidas" % linha["concurso"])
    return {
        "concurso": int(linha["concurso"]),
        "data": linha["data"],
        "local": linha["local"] or None,
        "cidade": linha["cidade"] or None,
        "uf": linha["uf"] or None,
        "dezenas": dezenas,
        "evento": linha["evento"] or None,
    }


def main():
    with ORIGEM.open(encoding="utf-8", newline="") as f:
        concursos = [converter(l) for l in csv.DictReader(f)]
    numeros = [c["concurso"] for c in concursos]
    if numeros != list(range(1, len(numeros) + 1)):
        raise ValueError("Há concursos faltando, repetidos ou fora de ordem")

    # Um concurso por linha: arquivo compacto e com diff legível.
    corpo = ",\n".join(
        json.dumps(c, ensure_ascii=False, separators=(",", ":")) for c in concursos)
    texto = "[\n" + corpo + "\n]"
    DESTINO.mkdir(exist_ok=True)
    (DESTINO / "megasena.json").write_bytes((texto + "\n").encode("utf-8"))
    (DESTINO / "megasena.js").write_bytes(
        ("// Gerado por scripts/csv_para_json.py. Não edite.\n"
         "window.CONCURSOS = " + texto + ";\n").encode("utf-8"))
    print("%d concursos, até %s" % (len(concursos), concursos[-1]["data"]))


if __name__ == "__main__":
    main()
