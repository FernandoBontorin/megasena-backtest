// Motor de backtest. Sem dependências: roda no navegador e no Node (testes).
//
// Segue a API da versão original em Scala:
//   strategy(previous, next, options) => Option[Hit]
// Aqui a estratégia devolve só as dezenas, e o motor confere o acerto. Assim ela
// recebe do próximo concurso apenas o número e a data, nunca o resultado. Para o
// concurso N, o histórico vai de 1 a N-1.
(function (raiz) {
  "use strict";

  const TOTAL = 60;
  const PRECO_BASE = 6; // R$ por combinação de 6 dezenas (dezembro de 2026)
  const MIN_DEZENAS = 6;
  const MAX_DEZENAS = 20;

  function combinacoes(n, k) {
    if (k < 0 || k > n) return 0;
    let r = 1;
    for (let i = 1; i <= k; i++) r = (r * (n - k + i)) / i;
    return Math.round(r);
  }

  const preco = (dezenas) => combinacoes(dezenas, 6) * PRECO_BASE;

  // Chance de um bilhete de n dezenas acertar exatamente k das 6 sorteadas.
  const chance = (n, k) =>
    (combinacoes(n, k) * combinacoes(TOTAL - n, 6 - k)) / combinacoes(TOTAL, 6);

  // Prêmios de um bilhete múltiplo: cada combinação de 6 é uma aposta.
  function premios(n, acertos) {
    const p = (faixa) => combinacoes(acertos, faixa) * combinacoes(n - acertos, 6 - faixa);
    return { sena: p(6), quina: p(5), quadra: p(4) };
  }

  // Gerador determinístico (mulberry32): mesma semente, mesmos números.
  function gerador(semente) {
    let a = semente >>> 0;
    return function () {
      a = (a + 0x6d2b79f5) >>> 0;
      let t = a;
      t = Math.imul(t ^ (t >>> 15), t | 1);
      t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }

  const recorte = (anteriores, janela) =>
    janela > 0 ? anteriores.slice(-janela) : anteriores;

  function contar(concursos) {
    const c = new Array(TOTAL + 1).fill(0);
    // Laços por índice: esta conta roda a cada concurso do backtest.
    for (let i = 0; i < concursos.length; i++) {
      const d = concursos[i].dezenas;
      for (let k = 0; k < 6; k++) c[d[k]]++;
    }
    return c;
  }

  // As n dezenas de maior nota; no empate, a menor dezena primeiro.
  function melhores(nota, n) {
    const d = [];
    for (let i = 1; i <= TOTAL; i++) d.push(i);
    return d.sort((a, b) => nota[b] - nota[a] || a - b).slice(0, n);
  }

  function atrasos(anteriores) {
    const nota = new Array(TOTAL + 1).fill(Infinity);
    let faltam = TOTAL;
    for (let i = anteriores.length - 1; i >= 0 && faltam; i--)
      for (const d of anteriores[i].dezenas)
        if (nota[d] === Infinity) {
          nota[d] = anteriores.length - 1 - i;
          faltam--;
        }
    // Infinity - Infinity daria NaN na ordenação.
    return nota.map((x) => (x === Infinity ? anteriores.length + 1 : x));
  }

  function embaralhar(prox, o) {
    const g = gerador(Math.imul(o.semente | 0, 0x9e3779b1) ^ Math.imul(prox.concurso, 0x85ebca6b));
    const d = [];
    for (let i = 1; i <= TOTAL; i++) d.push(i);
    for (let i = 0; i < TOTAL - 1; i++) {
      const j = i + Math.floor(g() * (TOTAL - i));
      [d[i], d[j]] = [d[j], d[i]];
    }
    return d;
  }

  // Cada critério põe as 60 dezenas em ordem de preferência.
  const CRITERIOS = {
    mais: { nome: "mais sorteadas", usaJanela: true,
      ordenar: (ant, prox, o) => melhores(contar(recorte(ant, o.janela)), TOTAL) },
    menos: { nome: "menos sorteadas", usaJanela: true,
      ordenar: (ant, prox, o) => melhores(contar(recorte(ant, o.janela)).map((x) => -x), TOTAL) },
    atrasadas: { nome: "mais atrasadas",
      ordenar: (ant) => melhores(atrasos(ant), TOTAL) },
    recentes: { nome: "últimas a sair",
      ordenar: (ant) => melhores(atrasos(ant).map((x) => -x), TOTAL) },
    aleatoria: { nome: "ao acaso", usaSemente: true,
      ordenar: (ant, prox, o) => embaralhar(prox, o) },
  };

  const FILTROS = {
    todas: { nome: "de todas", aceita: () => true },
    pares: { nome: "só pares", aceita: (d) => d % 2 === 0 },
    impares: { nome: "só ímpares", aceita: (d) => d % 2 === 1 },
    baixas: { nome: "de 01 a 30", aceita: (d) => d <= 30 },
    altas: { nome: "de 31 a 60", aceita: (d) => d > 30 },
  };

  const simples = (criterio) => (ant, prox, o) =>
    CRITERIOS[criterio].ordenar(ant, prox, o).slice(0, o.dezenas);

  // Junta partes { criterio, quantidade, janela, filtro }, na ordem dada. Se uma
  // dezena já entrou por uma parte anterior, a parte usa a próxima da sua ordem.
  function misturar(ant, prox, o) {
    const jogo = [];
    for (const p of o.partes) {
      const ordem = CRITERIOS[p.criterio].ordenar(ant, prox, { janela: p.janela, semente: o.semente });
      jogo.push(...ordem.filter((d) => FILTROS[p.filtro].aceita(d) && !jogo.includes(d))
        .slice(0, p.quantidade));
    }
    return jogo;
  }

  const ESTRATEGIAS = [
    {
      id: "menos",
      nome: "Menos sorteadas",
      descricao: "Aposta nas dezenas que menos saíram. Era a ideia da lessNumbersHits, do projeto em Scala.",
      usaJanela: true,
      jogar: simples("menos"),
    },
    {
      id: "mais",
      nome: "Mais sorteadas",
      descricao: "Aposta nas dezenas que mais saíram.",
      usaJanela: true,
      jogar: simples("mais"),
    },
    {
      id: "atrasadas",
      nome: "Mais atrasadas",
      descricao: "Aposta nas dezenas há mais concursos sem sair.",
      jogar: simples("atrasadas"),
    },
    {
      id: "recentes",
      nome: "Repetir as últimas",
      descricao: "Aposta nas dezenas que saíram há menos tempo.",
      jogar: simples("recentes"),
    },
    {
      id: "equilibrada",
      nome: "Pares e ímpares",
      descricao: "Metade pares e metade ímpares, com as mais sorteadas de cada grupo.",
      usaJanela: true,
      jogar: (ant, prox, o) => {
        const ordem = melhores(contar(recorte(ant, o.janela)), TOTAL);
        const pares = Math.floor(o.dezenas / 2);
        return ordem.filter((d) => d % 2 === 0).slice(0, pares)
          .concat(ordem.filter((d) => d % 2 === 1).slice(0, o.dezenas - pares));
      },
    },
    {
      id: "aleatoria",
      nome: "Surpresinha",
      descricao: "Dezenas ao acaso, repetíveis pela semente. Serve de comparação.",
      usaSemente: true,
      jogar: simples("aleatoria"),
    },
    {
      id: "mista",
      nome: "Misturar critérios",
      descricao: "Monte o bilhete por partes. Uma dezena já escolhida dá lugar à próxima da mesma lista.",
      usaPartes: true,
      jogar: misturar,
    },
    {
      id: "fixa",
      nome: "Meus números",
      descricao: "O mesmo jogo em todos os concursos. Marque as dezenas no volante.",
      usaVolante: true,
      jogar: (ant, prox, o) => o.fixas,
    },
  ];

  function validar(jogo, dezenas) {
    if (!Array.isArray(jogo)) throw new Error("A estratégia precisa devolver uma lista de dezenas.");
    const ok = jogo.every((d) => Number.isInteger(d) && d >= 1 && d <= TOTAL);
    if (!ok || new Set(jogo).size !== jogo.length)
      throw new Error("As dezenas devem ser inteiros de 1 a 60, sem repetição.");
    if (jogo.length !== dezenas)
      throw new Error("A estratégia devolveu " + jogo.length + " dezenas, e o bilhete tem " + dezenas + ".");
    return jogo;
  }

  // Percorre os concursos em ordem. O primeiro só alimenta o histórico.
  // opcoes: { dezenas, janela, semente, fixas, partes, desde, soVirada }
  function executar(jogar, concursos, opcoes) {
    const n = opcoes.dezenas;
    // Congelados e entregues em cópia: uma estratégia não consegue alterar o histórico.
    for (const c of concursos) Object.freeze(Object.freeze(c).dezenas);
    const anteriores = concursos.slice(0, 1);
    const distribuicao = [0, 0, 0, 0, 0, 0, 0];
    const total = { sena: 0, quina: 0, quadra: 0 };
    const jogos = [];
    for (let i = 1; i < concursos.length; i++) {
      const c = concursos[i];
      const vale = c.concurso >= (opcoes.desde || 0) &&
        (!opcoes.soVirada || c.evento === "Mega da Virada");
      if (vale) {
        const proximo = { concurso: c.concurso, data: c.data, evento: c.evento };
        const jogo = validar(jogar(anteriores.slice(), proximo, opcoes), n);
        const acertadas = c.dezenas.filter((d) => jogo.includes(d));
        const k = acertadas.length;
        distribuicao[k]++;
        const p = premios(n, k);
        total.sena += p.sena;
        total.quina += p.quina;
        total.quadra += p.quadra;
        jogos.push({ concurso: c, acertos: k, acertadas });
      }
      anteriores.push(c);
    }
    const soma = distribuicao.reduce((s, q, k) => s + q * k, 0);
    return {
      jogos,
      distribuicao,
      premios: total,
      apostas: jogos.length,
      custo: jogos.length * preco(n),
      media: jogos.length ? soma / jogos.length : 0,
      mediaEsperada: (6 * n) / TOTAL,
      esperado: distribuicao.map((_, k) => chance(n, k) * jogos.length),
    };
  }

  const api = {
    TOTAL, MIN_DEZENAS, MAX_DEZENAS, ESTRATEGIAS, CRITERIOS, FILTROS,
    combinacoes, preco, chance, premios, validar, executar,
  };
  if (typeof module !== "undefined" && module.exports) module.exports = api;
  else raiz.Motor = api;
})(typeof self !== "undefined" ? self : this);
