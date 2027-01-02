#!/usr/bin/env python3
"""Inclui os concursos novos em todos os lugares que os usam (só biblioteca padrão).

Uso: python scripts/atualizar_concursos.py

Baixa o histórico, confere que nada do que já tínhamos mudou e atualiza
dados/, assets/ e os programas prontos em dist/. O progresso da busca não é
tocado: ao abrir, o buscador recalcula os rankings com os concursos novos e as
próximas seeds já contam com eles. Feche e abra o buscador depois.
"""
import csv
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
CSV = RAIZ / "dados" / "megasena.csv"
JSON = RAIZ / "assets" / "megasena.json"


def ler(caminho):
    with open(str(caminho), encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def sorteio(linha):
    return [linha["concurso"], linha["data"]] + [linha["n%d" % i] for i in range(1, 7)]


def rodar(nome, *args):
    subprocess.run([sys.executable, str(RAIZ / "scripts" / nome)] + list(args),
                   check=True, stdout=subprocess.DEVNULL)


def copiar(origem, destino):
    """Troca de uma vez: quem lê vê o arquivo antigo ou o novo."""
    temporario = str(destino) + ".tmp"
    shutil.copyfile(str(origem), temporario)
    os.replace(temporario, str(destino))


def main():
    antes = ler(CSV)
    with tempfile.TemporaryDirectory() as pasta:
        baixado = Path(pasta) / "megasena.csv"
        rodar("coletar_megasena.py", str(baixado))
        depois = ler(baixado)
        for velho, novo in zip(antes, depois):
            if sorteio(velho) != sorteio(novo):
                sys.exit("O concurso %s veio diferente do que já tínhamos. Nada foi mudado.\n"
                         "antes:  %s\nagora:  %s" % (velho["concurso"], sorteio(velho), sorteio(novo)))
        if len(depois) < len(antes):
            sys.exit("Vieram menos concursos do que já tínhamos. Nada foi mudado.")
        if len(depois) > len(antes):
            copiar(baixado, CSV)

    # Mesmo sem novidade, completa uma atualização que tenha parado no meio.
    rodar("csv_para_json.py")
    for programa in sorted((RAIZ / "dist").glob("*/assets/megasena.json")):
        copiar(JSON, programa)

    for c in depois[len(antes):]:
        print("Novo: concurso %s, de %s, com %s" % (
            c["concurso"], c["data"], " ".join("%02d" % int(c["n%d" % i]) for i in range(1, 7))))
    print("%d concursos novos. Último: %s, de %s." % (
        len(depois) - len(antes), depois[-1]["concurso"], depois[-1]["data"]))
    if len(depois) > len(antes):
        print("Feche e abra o buscador para ele usar os concursos novos.")


if __name__ == "__main__":
    try:
        main()
    except (subprocess.CalledProcessError, OSError) as e:
        sys.exit("Erro: %s" % e)
