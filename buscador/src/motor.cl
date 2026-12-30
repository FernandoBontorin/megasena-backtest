// O filtro de motor.rs na placa de vídeo. Cada item avalia uma seed.
//
// Constantes da compilação: N (concursos, múltiplo de 16), K (embaralhamentos).
// As marcas ANTERIORES, BLOCO e SEQUENCIA são trocadas por código gerado em
// gpu.rs, com variáveis soltas: vetores indexados iriam para a memória, e o
// cálculo ficaria mais de dez vezes mais lento.

#define TODAS 0x0FFFFFFFFFFFFFFFUL

ulong misturar(ulong z) {
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
    return z ^ (z >> 31);
}

// As posições que acertaram o concurso i. O hash é o de sorteio::escolher.
inline ulong acertos(uint a, uint b, uint i, __global const ulong* restrict tabela,
                     __global const uint* restrict sais) {
    uint x = a + sais[i];
    x = (x ^ (x >> 16)) * 0x85EBCA6BU ^ b;
    x = (x ^ (x >> 13)) * 0xC2B2AE35U;
    x ^= x >> 16;
    uint giro = ((x >> 8) * 60U) >> 24;
    ulong m = tabela[i * K + (x & (K - 1))];
    return (m << giro | m >> (60 - giro)) & TODAS;
}

// Soma três bits em cada uma das 60 posições: a + b + c = 2 * alto + baixo.
#define SOMAR(alto, baixo, a, b, c) { \
    ulong meia = (a) ^ (b); ulong terceiro = (c); \
    alto = ((a) & (b)) | (meia & terceiro); \
    baixo = meia ^ terceiro; }

__kernel void filtrar(ulong inicio, __global const ulong* restrict tabela,
                      __global const uint* restrict sais, __constant uint* restrict cortes,
                      __global volatile uint* restrict quantas, __global uint* restrict saida) {
    uint item = get_global_id(0);
    ulong z = misturar(inicio + item + 0x9E3779B97F4A7C15UL);
    uint a = (uint)z, b = (uint)(z >> 32);
    ulong p0 = 0, p1 = 0, p2 = 0, p3 = 0, p4 = 0, p5 = 0;
    ulong p6 = 0, p7 = 0, p8 = 0, p9 = 0, p10 = 0, p11 = 0;
    ulong seguidos = 0;
    //ANTERIORES

    for (uint i = 0; i < N; i += 16) {
        //BLOCO
        ulong t1, t2, f1, f2, e1, e2, c, n;
        SOMAR(t1, p0, p0, m0, m1) SOMAR(t2, p0, p0, m2, m3) SOMAR(f1, p1, p1, t1, t2)
        SOMAR(t1, p0, p0, m4, m5) SOMAR(t2, p0, p0, m6, m7) SOMAR(f2, p1, p1, t1, t2)
        SOMAR(e1, p2, p2, f1, f2)
        SOMAR(t1, p0, p0, m8, m9) SOMAR(t2, p0, p0, m10, m11) SOMAR(f1, p1, p1, t1, t2)
        SOMAR(t1, p0, p0, m12, m13) SOMAR(t2, p0, p0, m14, m15) SOMAR(f2, p1, p1, t1, t2)
        SOMAR(e2, p2, p2, f1, f2)
        SOMAR(c, p3, p3, e1, e2)
        #define VAI_UM(p) n = p & c; p ^= c; c = n;
        VAI_UM(p4) VAI_UM(p5) VAI_UM(p6) VAI_UM(p7) VAI_UM(p8) VAI_UM(p9) VAI_UM(p10)
        p11 ^= c;
        //SEQUENCIA
    }

    // As 20 melhores posições, uma por vez. No empate, a menor.
    ulong livres = TODAS, melhores6 = 0;
    uint total = 0;
    int passa = 0;
    for (int k = 1; k <= 20; k++) {
        ulong s = livres, t;
        uint valor = 0;
        #define MAIOR(p, j) t = s & p; if (t) { s = t; valor |= 1U << j; }
        MAIOR(p11, 11) MAIOR(p10, 10) MAIOR(p9, 9) MAIOR(p8, 8) MAIOR(p7, 7) MAIOR(p6, 6)
        MAIOR(p5, 5) MAIOR(p4, 4) MAIOR(p3, 3) MAIOR(p2, 2) MAIOR(p1, 1) MAIOR(p0, 0)
        livres ^= s & (0UL - s);
        total += valor;
        if (k == 1) passa = valor >= cortes[15]; // a melhor posição da seed
        if (k == 6) melhores6 = TODAS ^ livres;
        if (k >= 6) passa |= total >= cortes[k - 6];
    }
    if (passa || (seguidos & melhores6)) saida[atomic_inc(quantas)] = item;
}
