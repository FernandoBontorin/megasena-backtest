// O filtro de motor.rs na placa de vídeo. Cada item avalia uma seed.
//
// Constantes da compilação: N (concursos, múltiplo de 32), K (embaralhamentos),
// SUSPEITA, VARIAS e BITS_ITEM (o formato da saída).
// As marcas ANTERIORES e METADE são trocadas por código gerado em
// gpu.rs, com variáveis soltas: vetores indexados iriam para a memória, e o
// cálculo ficaria mais de dez vezes mais lento.

#define TODAS 0x0FFFFFFFFFFFFFFFUL

static inline ulong misturar(ulong z) {
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
    return z ^ (z >> 31);
}

// As posições que acertaram o concurso i. O hash é o de sorteio::escolher.
static inline ulong acertos(uint a, uint b, uint i, __global const ulong* restrict tabela,
                     __constant uint* restrict sais) {
    uint x = a + sais[i];
    x = (x ^ (x >> 16)) * 0x85EBCA6BU ^ b;
    x = (x ^ (x >> 13)) * 0xC2B2AE35U;
    x ^= x >> 16;
    uint giro = mul_hi(x & 0xFFFFFF00U, 60U); // ((x >> 8) * 60) >> 24
    ulong m = tabela[i * K + (x & (K - 1))];
    m = m << giro | m >> (60 - giro);
    // Nada lê os 4 bits de cima, mas limpá-los foi mais rápido em uma RTX 2070.
    return m & TODAS;
}

// Soma três bits em cada uma das 60 posições: a + b + c = 2 * alto + baixo.
#define SOMAR(alto, baixo, a, b, c) { \
    ulong x_ = (a), y_ = (b), z_ = (c); \
    ulong meia = x_ ^ y_; \
    alto = (x_ & y_) | (meia & z_); \
    baixo = meia ^ z_; }

__kernel void filtrar(ulong inicio, __global const ulong* restrict tabela,
                      __constant uint* restrict sais, __constant uint* restrict cortes,
                      __global volatile uint* restrict quantas, __global uint* restrict saida,
                      __constant ulong* restrict premios) {
    uint item = get_global_id(0);
    ulong z = misturar(inicio + item + 0x9E3779B97F4A7C15UL);
    uint a = (uint)z, b = (uint)(z >> 32);
    ulong p0 = 0, p1 = 0, p2 = 0, p3 = 0, p4 = 0, p5 = 0;
    ulong p6 = 0, p7 = 0, p8 = 0, p9 = 0, p10 = 0, p11 = 0;
    ulong seguidos = 0;
    //ANTERIORES

    #define SOMAR16(c) { \
        ulong t1, t2, f1, f2, e1, e2; \
        SOMAR(t1, p0, p0, m0, m1) SOMAR(t2, p0, p0, m2, m3) SOMAR(f1, p1, p1, t1, t2) \
        SOMAR(t1, p0, p0, m4, m5) SOMAR(t2, p0, p0, m6, m7) SOMAR(f2, p1, p1, t1, t2) \
        SOMAR(e1, p2, p2, f1, f2) \
        SOMAR(t1, p0, p0, m8, m9) SOMAR(t2, p0, p0, m10, m11) SOMAR(f1, p1, p1, t1, t2) \
        SOMAR(t1, p0, p0, m12, m13) SOMAR(t2, p0, p0, m14, m15) SOMAR(f2, p1, p1, t1, t2) \
        SOMAR(e2, p2, p2, f1, f2) \
        SOMAR(c, p3, p3, e1, e2) }
    #define VAI_UM(p) n = p & c; p ^= c; c = n;

    for (uint i = 0; i < N; i += 32) {
        ulong c0, c1, c, n;
        //METADE 0
        //METADE 1
        SOMAR(c, p4, p4, c0, c1)
        VAI_UM(p5) VAI_UM(p6) VAI_UM(p7) VAI_UM(p8) VAI_UM(p9) VAI_UM(p10)
        p11 ^= c;
    }
    // As 20 melhores posições, uma por vez. No empate, a menor.
    ulong livres = TODAS, melhores6 = 0;
    // A colocação de cada uma das 20, de 0 a 19, em 5 planos de bits.
    ulong o0 = 0, o1 = 0, o2 = 0, o3 = 0, o4 = 0;
    uint total = 0;
    int passa = 0;
    for (int k = 1; k <= 20; k++) {
        ulong s = livres, t;
        uint valor = 0;
        #define MAIOR(p, j) t = s & p; if (t) { s = t; valor |= 1U << j; }
        MAIOR(p11, 11) MAIOR(p10, 10) MAIOR(p9, 9) MAIOR(p8, 8) MAIOR(p7, 7) MAIOR(p6, 6)
        MAIOR(p5, 5) MAIOR(p4, 4) MAIOR(p3, 3) MAIOR(p2, 2) MAIOR(p1, 1) MAIOR(p0, 0)
        s &= 0UL - s;
        livres ^= s;
        if ((k - 1) & 1) o0 |= s;
        if ((k - 1) & 2) o1 |= s;
        if ((k - 1) & 4) o2 |= s;
        if ((k - 1) & 8) o3 |= s;
        if ((k - 1) & 16) o4 |= s;
        total += valor;
        if (k == 1) passa = valor >= cortes[15]; // a melhor posição da seed
        if (k == 6) melhores6 = TODAS ^ livres;
        if (k >= 6) passa |= total >= cortes[k - 6];
    }

    // Segunda passada, para os prêmios de todos os tamanhos de bilhete: veja
    // Faixas em avaliacao.rs. Só cerca de 9% dos concursos têm 4 acertos ou mais
    // nas 20 melhores posições. O primeiro laço marca quais, um bit por concurso.
    ulong melhores = TODAS ^ livres;
    uint marcados[N / 32 + 1];
    #define MARCAR(j) m = m << 1 | (uint)popcount(acertos(a, b, i + (j), tabela, sais) & melhores) >> 2;
    #define MARCAR4(j) MARCAR(j) MARCAR(j + 1) MARCAR(j + 2) MARCAR(j + 3)
    #define MARCAR16(j) MARCAR4(j) MARCAR4(j + 4) MARCAR4(j + 8) MARCAR4(j + 12)
    for (uint i = 0; i < N; i += 32) {
        uint m = 0;
        MARCAR16(0) MARCAR16(16)
        marcados[i / 32] = m;
    }
    marcados[N / 32] = 0;

    // O segundo conta em que colocação ficou o quarto, o quinto e o sexto acerto:
    // 45 contadores, também em planos de bits. Cada volta trata um acerto, e cada
    // item avança no seu ritmo, porque um laço por concurso faria o grupo inteiro
    // esperar pelo item mais lento. Contadores na memória local reduziriam os
    // grupos que a placa roda ao mesmo tempo.
    ulong q0 = 0, q1 = 0, q2 = 0, q3 = 0, q4 = 0, q5 = 0;
    ulong q6 = 0, q7 = 0, q8 = 0, q9 = 0, q10 = 0, q11 = 0;
    #define PIOR(o, v) t = s & o; if (t) { s = t; d += v; }
    #define JUNTAR(q, r) { ulong meia = q ^ r; n = (q & r) | (meia & c); q = meia ^ c; c = n; }
    uint w = 0, m = marcados[0], quantos = 3;
    ulong x = 0;
    while (w < N / 32) {
        ulong r0 = 0, r1 = 0, r2 = 0, r3 = 0, r4 = 0, c, n;
        // Até 31 por vez cabem nos 5 planos r.
        for (uint volta = 0; volta < 31; volta++) {
            if (quantos < 4 && !m && w < N / 32) m = marcados[++w];
            if (quantos < 4 && m) {
                uint j = clz(m);
                m ^= 0x80000000U >> j;
                x = acertos(a, b, w * 32 + j, tabela, sais) & melhores;
                quantos = popcount(x);
            }
            c = 0;
            if (quantos > 3) {
                // O pior dos acertos que restam diz qual é o menor bilhete com
                // essa quantidade de acertos.
                ulong s = x, t;
                uint d = 0;
                PIOR(o4, 16) PIOR(o3, 8) PIOR(o2, 4) PIOR(o1, 2) PIOR(o0, 1)
                x ^= s;
                quantos--;
                c = 1UL << (max(d, 5U) - 5 + 15 * (quantos - 3));
            }
            VAI_UM(r0) VAI_UM(r1) VAI_UM(r2) VAI_UM(r3)
            r4 ^= c;
        }
        c = 0;
        JUNTAR(q0, r0) JUNTAR(q1, r1) JUNTAR(q2, r2) JUNTAR(q3, r3) JUNTAR(q4, r4)
        VAI_UM(q5) VAI_UM(q6) VAI_UM(q7) VAI_UM(q8) VAI_UM(q9) VAI_UM(q10)
        q11 ^= c;
    }

    #define BIT(q, i) ((uint)(q >> (i)) & 1U)
    #define CONTADOR(i) (BIT(q0, i) | BIT(q1, i) << 1 | BIT(q2, i) << 2 | BIT(q3, i) << 3 \
        | BIT(q4, i) << 4 | BIT(q5, i) << 5 | BIT(q6, i) << 6 | BIT(q7, i) << 7 \
        | BIT(q8, i) << 8 | BIT(q9, i) << 9 | BIT(q10, i) << 10 | BIT(q11, i) << 11)
    // Concursos com pelo menos 4, 5 e 6 acertos, do menor bilhete para o maior.
    uint quatro = 0, cinco = 0, seis = 0;
    for (uint d = 0; d < 15; d++) {
        quatro += CONTADOR(d);
        cinco += CONTADOR(d + 15);
        seis += CONTADOR(d + 30);
        for (uint i = d * 28; i < d * 28 + 28; i += 4)
            passa |= (quatro - cinco) * premios[i] + (cinco - seis) * premios[i + 1]
                + seis * premios[i + 2] >= premios[i + 3];
    }
    // Quem só tem a suspeita de uma sequência sai marcada com a posição, e a CPU
    // confere. São poucas, e a conferência aqui deixaria todas mais lentas.
    seguidos &= melhores6;
    if (passa || seguidos) {
        uint posicao = 63 - (uint)clz(seguidos);
        if (seguidos & (seguidos - 1)) posicao = VARIAS;
        saida[atomic_inc(quantas)] = passa ? item : item | posicao << BITS_ITEM | SUSPEITA;
    }
}