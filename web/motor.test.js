// Rode com: node --test web/
const test = require("node:test");
const assert = require("node:assert");
const M = require("./motor.js");
const concursos = require("../assets/megasena.json");

const opcoes = { dezenas: 6, janela: 0, semente: 1, fixas: [4, 5, 30, 33, 41, 52] };
const parte = (criterio, quantidade, filtro = "todas", janela = 0) => ({ criterio, quantidade, filtro, janela });
const estrategia = (id) => M.ESTRATEGIAS.find((e) => e.id === id);

test("tabela de preços da Caixa", () => {
  const tabela = {
    6: 6, 7: 42, 8: 168, 9: 504, 10: 1260, 15: 30030,
    16: 48048, 17: 74256, 18: 111384, 19: 162792, 20: 232560,
  };
  for (const [n, v] of Object.entries(tabela)) assert.equal(M.preco(+n), v);
  assert.equal(Math.round(1 / M.chance(6, 6)), 50063860);
});

test("chances somam 1 em qualquer bilhete", () => {
  for (let n = 6; n <= 20; n++) {
    let s = 0;
    for (let k = 0; k <= 6; k++) s += M.chance(n, k);
    assert.ok(Math.abs(s - 1) < 1e-12);
  }
});

test("prêmios de bilhete múltiplo", () => {
  assert.deepEqual(M.premios(6, 6), { sena: 1, quina: 0, quadra: 0 });
  assert.deepEqual(M.premios(7, 6), { sena: 1, quina: 6, quadra: 0 });
  assert.deepEqual(M.premios(8, 5), { sena: 0, quina: 3, quadra: 15 });
});

test("todas as estratégias geram jogos válidos em todos os concursos", () => {
  for (const e of M.ESTRATEGIAS)
    for (const dezenas of [6, 7, 20]) {
      const fixas = Array.from({ length: dezenas }, (_, i) => i + 1);
      const partes = [parte("mais", 3), parte("menos", dezenas - 3)];
      const r = M.executar(e.jogar, concursos, { ...opcoes, dezenas, fixas, partes });
      assert.equal(r.apostas, concursos.length - 1, e.id);
      assert.equal(r.custo, r.apostas * M.preco(dezenas));
    }
});

test("a estratégia não vê o resultado do concurso em que aposta", () => {
  M.executar((ant, prox, o) => {
    assert.equal(prox.dezenas, undefined);
    assert.equal(ant[ant.length - 1].concurso, prox.concurso - 1);
    return o.fixas;
  }, concursos.slice(0, 50), opcoes);
});

test("no concurso N, toda estratégia joga igual com o futuro apagado", () => {
  const partes = [parte("mais", 2), parte("menos", 1), parte("atrasadas", 1), parte("recentes", 1), parte("aleatoria", 1)];
  for (const e of M.ESTRATEGIAS) {
    const vistos = new Map();
    M.executar((ant, prox, o) => {
      assert.equal(ant.length, prox.concurso - 1);
      const jogo = e.jogar(ant, prox, o);
      vistos.set(prox.concurso, jogo);
      return jogo;
    }, concursos, { ...opcoes, partes });
    for (const n of [2, 100, 1500, 3099]) {
      const passado = concursos.filter((c) => c.concurso < n);
      assert.deepEqual(vistos.get(n), e.jogar(passado, { concurso: n }, { ...opcoes, partes }), e.id + " " + n);
    }
  }
});

test("a estratégia não consegue alterar o histórico", () => {
  const poucos = concursos.slice(0, 20);
  M.executar((ant, prox, o) => {
    assert.equal(ant.length, prox.concurso - 1);
    assert.throws(() => ant[0].dezenas.push(1));
    ant.length = 0;
    return o.fixas;
  }, poucos, opcoes);
});

test("mistura: 3 mais e 3 menos sorteadas", () => {
  const o = { ...opcoes, partes: [parte("mais", 3), parte("menos", 3)] };
  const jogo = estrategia("mista").jogar(concursos, { concurso: 3100 }, o);
  assert.deepEqual(jogo.slice(0, 3), estrategia("mais").jogar(concursos, {}, opcoes).slice(0, 3));
  assert.deepEqual(jogo.slice(3), estrategia("menos").jogar(concursos, {}, opcoes).slice(0, 3));
});

test("mistura: sem repetir dezena, com filtro e histórico por parte", () => {
  const mista = (partes) => estrategia("mista").jogar(concursos, { concurso: 3100 }, { ...opcoes, partes });
  const mais = M.CRITERIOS.mais.ordenar(concursos, {}, { janela: 0 });
  assert.deepEqual(mista([parte("mais", 3), parte("mais", 3)]), mais.slice(0, 6));
  assert.deepEqual(mista([parte("mais", 6, "pares")]), mais.filter((d) => d % 2 === 0).slice(0, 6));
  assert.deepEqual(mista([parte("mais", 6, "todas", 50)]),
    M.CRITERIOS.mais.ordenar(concursos.slice(-50), {}, { janela: 0 }).slice(0, 6));
  for (const f of Object.keys(M.FILTROS)) {
    const jogo = mista([parte("menos", 10), parte("mais", 10, f)]);
    assert.equal(new Set(jogo).size, 20);
    assert.ok(jogo.slice(10).every(M.FILTROS[f].aceita));
  }
});

test("menos e mais sorteadas batem com uma contagem direta", () => {
  const c = new Array(61).fill(0);
  concursos.forEach((r) => r.dezenas.forEach((d) => c[d]++));
  const jogo = (id) => M.ESTRATEGIAS.find((e) => e.id === id).jogar(concursos, { concurso: 0 }, opcoes);
  const freq = c.slice(1).sort((a, b) => a - b);
  assert.deepEqual(jogo("menos").map((d) => c[d]), freq.slice(0, 6));
  assert.deepEqual(jogo("mais").map((d) => c[d]), freq.slice(-6).reverse());
});

test("filtros de início e de Mega da Virada", () => {
  const e = M.ESTRATEGIAS[0];
  assert.equal(M.executar(e.jogar, concursos, { ...opcoes, desde: 3000 }).apostas, concursos.length - 2999);
  const v = M.executar(e.jogar, concursos, { ...opcoes, soVirada: true });
  assert.equal(v.apostas, concursos.filter((c) => c.evento === "Mega da Virada").length);
});

test("jogo inválido é recusado", () => {
  for (const ruim of [[1, 2, 3], [1, 1, 2, 3, 4, 5], [0, 1, 2, 3, 4, 5], "x"])
    assert.throws(() => M.validar(ruim, 6));
});
