#!/usr/bin/env python3
"""Compila o buscador e monta o pacote da versão atual (só biblioteca padrão).

Uso: python scripts/montar_dist.py

Cria dist/megasena-backtest-buscador-vX.Y.Z, com tudo para rodar em outro
computador com Windows, e um .zip igual para enviar. A versão vem de
buscador/Cargo.toml. O progresso da busca nunca entra no pacote.
"""
import json
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
MANIFESTO = RAIZ / "buscador" / "Cargo.toml"
PROGRAMAS = ["buscador-janela.exe", "buscador.exe", "WebView2Loader.dll"]

LEIA_ME = """\
Buscador de seeds da Mega-Sena {versao}

COMO USAR
1. Extraia a pasta inteira do .zip. Não rode de dentro dele.
2. Abra buscador-janela.exe. A busca começa sozinha.
3. Feche quando quiser. Na próxima vez, ela continua de onde parou.

Não precisa instalar nada nem de internet. Mantenha todos os arquivos juntos.

O QUE PRECISA
- Windows 10 ou 11 de 64 bits.
- Placa de vídeo NVIDIA, AMD ou Intel, com o driver do fabricante atualizado.
  Sem ela, o programa usa só o processador e fica bem mais lento.
Só foi testado no Windows 11 com uma NVIDIA RTX 2070.

SE ALGO DER ERRADO
- "O Windows protegeu o computador": o programa não tem assinatura digital, e o
  Windows avisa. Se você confia em quem enviou, clique em Mais informações e
  em Executar assim mesmo.
- A janela não abre: instale o Microsoft Edge WebView2 Runtime, gratuito, em
  https://developer.microsoft.com/microsoft-edge/webview2/
  No Windows 11 ele já vem instalado.
- A placa aparece desligada: atualize o driver no site do fabricante. O driver
  que o próprio Windows instala pode vir sem o OpenCL, que o programa usa.
- O computador ficou lento ou quente: reduza Placa de vídeo e Processador na
  própria janela, ou clique em Parar.

PARA COMPARAR PLACAS
Usem a mesma versão, com a placa em 100%, o processador em 0 e nenhum jogo
aberto. Esperem um minuto e comparem as seeds por segundo.

AO MUDAR DE VERSÃO
O progresso fica na pasta dados-seeds-v3, que aparece aqui na primeira busca.
Feche o programa e mova essa pasta para dentro da versão nova.

Os sorteios são aleatórios. Acertar concursos passados não aumenta a chance no
próximo.

Código: https://github.com/FernandoBontorin/megasena-backtest
Licença Apache 2.0, no arquivo LICENSE. As licenças das bibliotecas usadas
estão em LICENCAS-DE-TERCEIROS.txt.
"""


def cargo(*args, **opcoes):
    comando = ["cargo", args[0], "--manifest-path", str(MANIFESTO)] + list(args[1:])
    return subprocess.run(comando, check=True, **opcoes)


def licencas(pacotes):
    """Os textos de licença das bibliotecas, juntando os que são iguais."""
    por_texto = {}
    for p in sorted(pacotes, key=lambda p: p["name"]):
        if p["source"] is None:
            continue
        nome = "%s %s (%s)" % (p["name"], p["version"], p["license"] or "ver o texto")
        pasta = Path(p["manifest_path"]).parent
        arquivos = [a for a in sorted(pasta.iterdir()) if a.is_file()
                    and a.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE"))]
        textos = [a.read_text(encoding="utf-8", errors="replace").strip() for a in arquivos]
        for t in textos or ["Sem arquivo de licença no pacote. Veja %s" % (p["repository"] or p["name"])]:
            por_texto.setdefault(t, []).append(nome)
    linha = "\n\n" + "=" * 78 + "\n"
    return linha.join("\n".join(nomes) + "\n\n" + t for t, nomes in por_texto.items())


def gravar(caminho, texto):
    # O BOM e o CRLF deixam o texto certo até em um Bloco de Notas antigo.
    with open(str(caminho), "w", encoding="utf-8-sig", newline="\r\n") as f:
        f.write(texto)


def main():
    metadados = json.loads(cargo("metadata", "--format-version", "1", "--locked",
                                 stdout=subprocess.PIPE).stdout.decode("utf-8"))
    pacotes = metadados["packages"]
    versao = next(p["version"] for p in pacotes if p["name"] == "buscador")
    cargo("build", "--release", "--locked")
    compilados = Path(metadados["target_directory"]) / "release"

    nome = "megasena-backtest-buscador-v" + versao
    destino = RAIZ / "dist" / nome
    # Só troca os arquivos do programa: a pasta pode ter o progresso de alguém.
    (destino / "assets").mkdir(parents=True, exist_ok=True)
    for a in PROGRAMAS:
        shutil.copy2(str(compilados / a), str(destino / a))
    shutil.copy2(str(RAIZ / "assets" / "megasena.json"), str(destino / "assets"))
    shutil.copy2(str(RAIZ / "LICENSE"), str(destino / "LICENSE"))
    gravar(destino / "LEIA-ME.txt", LEIA_ME.format(versao=versao))
    gravar(destino / "LICENCAS-DE-TERCEIROS.txt", licencas(pacotes))

    # A lista é fixa, para nada além do programa ir no .zip.
    arquivos = PROGRAMAS + ["assets/megasena.json", "LEIA-ME.txt", "LICENSE",
                            "LICENCAS-DE-TERCEIROS.txt"]
    pacote = destino.parent / (nome + ".zip")
    with zipfile.ZipFile(str(pacote), "w", zipfile.ZIP_DEFLATED) as z:
        for a in arquivos:
            z.write(str(destino / a), nome + "/" + a)
    print("%s\n%s (%.1f MB)" % (destino, pacote, pacote.stat().st_size / 1e6))


if __name__ == "__main__":
    try:
        main()
    except (subprocess.CalledProcessError, OSError) as e:
        sys.exit("Erro: %s" % e)
