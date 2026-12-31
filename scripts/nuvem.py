#!/usr/bin/env python3
"""Roda faixas da busca em máquinas da AWS (só biblioteca padrão e o AWS CLI).

Uso:
  python scripts/nuvem.py iniciar [--maquinas N] [--horas H] [--tipo T] [--teto D] [--sim]
  python scripts/nuvem.py acompanhar    traz os resultados até as máquinas acabarem
  python scripts/nuvem.py receber       traz os resultados uma vez
  python scripts/nuvem.py estado        mostra as máquinas ligadas
  python scripts/nuvem.py encerrar      encerra todas as máquinas do projeto

Sem --sim, iniciar só mostra o plano e o custo, e não liga nada.

Este computador coordena: reserva as faixas, envia o programa e busca os
resultados em um armazenamento privado (S3). As máquinas não têm portas abertas.
O que chega vai para dados-seeds-v3/receber, e a busca aberta une sozinha.

As credenciais são as de "aws login --profile megasena". Este script não as lê.
"""
import argparse
import datetime
import hashlib
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
PROGRESSO = RAIZ / "dados-seeds-v3"
PILHA = "megasena-buscador"
PERFIL = "megasena"
REGIAO = "us-east-1"
# Dólares por hora em us-east-1, sem desconto, em dezembro de 2026.
PRECOS = {"g5.xlarge": 1.006, "g6.xlarge": 0.8048, "g6e.xlarge": 1.861, "g7e.2xlarge": 3.36}
# Tempo a mais que a máquina pode ficar ligada, para começar e entregar.
MARGEM = 20
# Quantas vezes procurar vaga em todas as zonas, e os segundos entre elas.
VOLTAS = 5
ESPERA = 20
ARQUIVOS = ["resultados.csv", "estado.json"]


class Erro(Exception):
    pass


def aws(*args):
    """Chama o AWS CLI. Sem shell, nenhum valor pode virar comando."""
    comando = ["aws", "--profile", PERFIL, "--region", REGIAO, "--output", "json"] + list(args)
    try:
        r = subprocess.run(comando, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    except FileNotFoundError:
        raise Erro("o AWS CLI não está instalado")
    if r.returncode:
        raise Erro(r.stderr.decode("utf-8", "replace").strip() or "o AWS CLI falhou")
    texto = r.stdout.decode("utf-8", "replace").strip()
    return json.loads(texto) if texto.startswith(("{", "[")) else None


def pilha():
    saidas = aws("cloudformation", "describe-stacks", "--stack-name", PILHA)["Stacks"][0]["Outputs"]
    return {s["OutputKey"]: s["OutputValue"] for s in saidas}


def pacote():
    """O programa para Linux da versão atual, montado por montar_dist.py."""
    versao = re.search(r'^version = "(.+)"', (RAIZ / "buscador" / "Cargo.toml").read_text("utf-8"), re.M).group(1)
    nome = "megasena-backtest-buscador-v" + versao
    linux = RAIZ / "dist" / (nome + "-linux.tar.gz")
    programa = RAIZ / "dist" / nome / "buscador.exe"
    if not linux.exists() or not programa.exists():
        raise Erro("rode antes: python scripts/montar_dist.py")
    return linux, programa


def maquinas():
    reservas = aws("ec2", "describe-instances", "--filters", "Name=tag:Projeto,Values=" + PILHA)["Reservations"]
    lista = []
    for m in (m for r in reservas for m in r["Instances"]):
        etiquetas = {t["Key"]: t["Value"] for t in m.get("Tags", [])}
        lista.append({"id": m["InstanceId"], "tipo": m["InstanceType"], "estado": m["State"]["Name"],
                      "faixa": etiquetas.get("Faixa", "?"), "desde": m["LaunchTime"]})
    return lista


def ligadas():
    return [m for m in maquinas() if m["estado"] not in ("terminated", "shutting-down")]


def anotar(lista):
    """Guarda quais estão ligadas, para a janela do buscador mostrar."""
    maquinas = [{"faixa": int(m["faixa"]), "tipo": m["tipo"]} for m in lista if m["faixa"].isdigit()]
    arquivo = PROGRESSO / "maquinas.json"
    parte = PROGRESSO / "maquinas.json.parte"
    parte.write_text(json.dumps({"em": int(time.time()), "maquinas": maquinas}), "utf-8")
    os.replace(str(parte), str(arquivo))


def iniciar(o):
    if o.tipo not in PRECOS:
        raise Erro("tipo desconhecido. Use um destes: " + ", ".join(PRECOS))
    if not 1 <= o.maquinas <= 25:
        raise Erro("--maquinas deve ficar entre 1 e 25")
    if not 0.1 <= o.horas <= 12:
        raise Erro("--horas deve ficar entre 0.1 e 12")
    minutos = int(round(o.horas * 60))
    custo = o.maquinas * PRECOS[o.tipo] * (minutos + MARGEM) / 60
    print("%d x %s por %d min de busca. Custo máximo estimado: US$ %.2f, mais centavos de disco."
          % (o.maquinas, o.tipo, minutos, custo))
    if custo > o.teto:
        raise Erro("passa do teto de US$ %.2f. Reduza ou mude --teto" % o.teto)
    linux, programa = pacote()
    if not o.sim:
        print("Nada foi ligado. Repita com --sim para ligar.")
        return
    infra = pilha()
    soma = hashlib.sha256(linux.read_bytes()).hexdigest()
    aws("s3", "cp", "--only-show-errors", str(linux),
        "s3://%s/pacote/%s.tar.gz" % (infra["Armazenamento"], soma))
    r = subprocess.run([str(programa), "separar", str(o.maquinas), "--pasta", str(PROGRESSO)],
                       stdout=subprocess.PIPE, check=True)
    faixas = [int(n) for n in r.stdout.split()]
    prontas, falha = 0, None
    for faixa in faixas:
        etiquetas = [{"Key": k, "Value": v} for k, v in [
            ("Projeto", PILHA), ("Name", "%s-%d" % (PILHA, faixa)), ("Faixa", str(faixa)),
            ("Minutos", str(minutos)), ("Pacote", soma)]]
        try:
            print("Faixa %d: máquina %s" % (faixa, ligar(o.tipo, infra, faixa, soma, etiquetas)), flush=True)
            prontas += 1
        except Erro as e:
            # As que já ligaram seguem. As faixas sem máquina ficam sem uso.
            falha = e
            break
    print("%d de %d máquinas ligadas por este pedido" % (prontas, len(faixas)))
    mostrar_estado()
    if falha:
        raise falha
    print("Acompanhe com: python scripts/nuvem.py acompanhar")


def ligar(tipo, infra, faixa, soma, etiquetas):
    falha = None
    # Nem toda zona tem o tipo pedido, ou vaga para ele. A falta costuma durar pouco.
    subredes = infra["Subredes"].split(",")
    for i, subrede in enumerate(subredes * VOLTAS):
        if i and i % len(subredes) == 0:
            time.sleep(ESPERA)
        try:
            # O token impede ligar duas máquinas se a mesma chamada se repetir.
            token = hashlib.sha256(("%s-%s-%d-%d" % (soma, tipo, faixa, i)).encode()).hexdigest()
            r = aws("ec2", "run-instances", "--launch-template",
                    "LaunchTemplateId=%s,Version=$Default" % infra["Modelo"],
                    "--instance-type", tipo, "--subnet-id", subrede, "--count", "1",
                    "--client-token", token, "--tag-specifications",
                    json.dumps([{"ResourceType": "instance", "Tags": etiquetas}]))
            return r["Instances"][0]["InstanceId"]
        except Erro as e:
            falha = e
            if not re.search(r"InsufficientInstanceCapacity|\(Unsupported\)", str(e)):
                break
    raise falha


def receber():
    """Baixa o que mudou. Os nomes locais nunca vêm da lista remota."""
    infra = pilha()
    reservadas = PROGRESSO / "faixas.json"
    faixas = [e["faixa"] for e in json.loads(reservadas.read_text("utf-8"))] if reservadas.exists() else []
    objetos = aws("s3api", "list-objects-v2", "--bucket", infra["Armazenamento"], "--prefix", "faixas/")
    datas = {c["Key"]: datetime.datetime.fromisoformat(c["LastModified"].replace("Z", "+00:00")).timestamp()
             for c in (objetos or {}).get("Contents", [])}
    novas = mudaram = 0
    for faixa in faixas:
        remoto = "faixas/%d/" % int(faixa)
        destino = PROGRESSO / "receber" / ("faixa-%d" % int(faixa))
        quando = {nome: datas.get(remoto + nome) for nome in ARQUIVOS}
        if None in quando.values():
            if remoto + "log.txt" in datas:
                destino.mkdir(parents=True, exist_ok=True)
                baixar(infra, remoto, destino, "log.txt")
                print("Faixa %d: só há o log, em %s" % (faixa, destino / "log.txt"))
            continue
        # Os dois: a máquina pode ter enviado só o primeiro na última vez.
        if all((destino / n).exists() and abs((destino / n).stat().st_mtime - d) < 1
               for n, d in quando.items()):
            continue
        destino.mkdir(parents=True, exist_ok=True)
        # O estado é baixado primeiro e aparece por último: assim o CSV sempre
        # contém tudo o que ele cita.
        try:
            for nome in reversed(ARQUIVOS):
                baixar(infra, remoto, destino, nome + ".parte", nome)
        except Erro as e:
            # A máquina enviou outra cópia durante a leitura. Fica para a próxima vez.
            if "PreconditionFailed" not in str(e):
                raise
            print("Faixa %d: mudou durante a leitura" % faixa)
            mudaram += 1
            continue
        for nome in ARQUIVOS:
            os.utime(str(destino / (nome + ".parte")), (quando[nome], quando[nome]))
            os.replace(str(destino / (nome + ".parte")), str(destino / nome))
        if remoto + "log.txt" in datas:
            baixar(infra, remoto, destino, "log.txt")
        print("Faixa %d: resultado novo" % faixa)
        novas += 1
    return mudaram


def baixar(infra, remoto, destino, local, nome=None):
    aws("s3", "cp", "--only-show-errors", "s3://%s/%s%s" % (infra["Armazenamento"], remoto, nome or local),
        str(destino / local))


def mostrar_estado():
    lista = ligadas()
    anotar(lista)
    for m in lista:
        print("%(id)s  %(tipo)s  faixa %(faixa)s  %(estado)s  desde %(desde)s" % m)
    print("%d máquinas ligadas" % len(lista))
    return len(lista)


def acompanhar():
    # Os arquivos crescem, e cada cópia vem inteira: baixa a cada cinco voltas.
    volta = falhas = 0
    while True:
        try:
            restam = mostrar_estado()
            pendentes = receber() if not restam or volta % 5 == 0 else 0
            falhas = 0
            if not restam and not pendentes:
                print("Todas as máquinas acabaram.")
                return
        except (Erro, OSError) as e:
            # Uma falha de rede passa. Login vencido, por exemplo, não.
            falhas += 1
            if falhas == 5 or "expired" in str(e):
                raise
            print("Falhou, vou tentar de novo: %s" % e)
        volta += 1
        time.sleep(120)


def encerrar():
    ids = [m["id"] for m in ligadas()]
    if ids:
        aws("ec2", "terminate-instances", "--instance-ids", *ids)
    anotar([])
    print("%d máquinas encerradas" % len(ids))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("comando", choices=["iniciar", "acompanhar", "receber", "estado", "encerrar"])
    p.add_argument("--maquinas", type=int, default=1)
    p.add_argument("--horas", type=float, default=1.0)
    p.add_argument("--tipo", default="g6e.xlarge")
    p.add_argument("--teto", type=float, default=5.0, help="custo máximo aceito, em dólares")
    p.add_argument("--sim", action="store_true", help="liga as máquinas de verdade")
    o = p.parse_args()
    if o.comando == "iniciar":
        iniciar(o)
    else:
        {"acompanhar": acompanhar, "receber": receber, "estado": mostrar_estado, "encerrar": encerrar}[o.comando]()


if __name__ == "__main__":
    try:
        main()
    except (Erro, OSError, subprocess.CalledProcessError) as e:
        sys.exit("Erro: %s" % e)
