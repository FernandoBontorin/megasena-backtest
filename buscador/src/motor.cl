// O filtro de motor.rs na placa de vídeo. Cada item avalia uma seed.
//
// Constantes da compilação: N (concursos, múltiplo de 32), K (embaralhamentos),
// SUSPEITA, VARIAS e BITS_ITEM (o formato da saída) e, para contar os prêmios, PREMIO.
// As marcas ANTERIORES e METADE são trocadas por código gerado em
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
                     __constant uint* restrict sais) {
    uint x = a + sais[i];
    x = (x ^ (x >> 16)) * 0x85EBCA6BU ^ b;
    x = (x ^ (x >> 13)) * 0xC2B2AE35U;
    x ^= x >> 16;
    uint giro = mul_hi(x & 0xFFFFFF00U, 60U); // ((x >> 8) * 60) >> 24
    ulong m = tabela[i * K + (x & (K - 1))];
    m = m << giro | m >> (60 - giro);
    // Os 4 bits de cima são lixo, e nada os lê. Medido em uma RTX 2070, limpá-los
    // só compensa no cálculo com prêmios.
    #ifdef PREMIO
    m &= TODAS;
    #endif
    return m;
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
                      __constant ulong* restrict premio, uint dezenas) {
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
    #ifdef PREMIO
    ulong bilhete = 0;
    #endif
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
        #ifdef PREMIO
        if (k == dezenas) bilhete = TODAS ^ livres;
        #endif
        if (k >= 6) passa |= total >= cortes[k - 6];
    }

    #ifdef PREMIO
    // Segunda passada: quantos concursos deram 4, 5 e 6 acertos. A cada 16
    // concursos, as três contagens cabem em 5 bits cada.
    uint quatro = 0, cinco = 0, seis = 0;
    for (uint i = 0; i < N; i += 16) {
        uint c = 0;
        #define CONTAR(j) c += (1U << (5U * (uint)popcount(acertos(a, b, i + j, tabela, sais) & bilhete))) >> 20;
        CONTAR(0) CONTAR(1) CONTAR(2) CONTAR(3) CONTAR(4) CONTAR(5) CONTAR(6) CONTAR(7)
        CONTAR(8) CONTAR(9) CONTAR(10) CONTAR(11) CONTAR(12) CONTAR(13) CONTAR(14) CONTAR(15)
        quatro += c & 31;
        cinco += (c >> 5) & 31;
        seis += c >> 10;
    }
    for (int i = 0; i < 28; i += 4)
        passa |= quatro * premio[i] + cinco * premio[i + 1] + seis * premio[i + 2] >= premio[i + 3];
    #endif

    // Quem só tem a suspeita de uma sequência sai marcada com a posição, e a CPU
    // confere. São poucas, e a conferência aqui deixaria todas mais lentas.
    seguidos &= melhores6;
    if (passa || seguidos) {
        uint posicao = 63 - (uint)clz(seguidos);
        if (seguidos & (seguidos - 1)) posicao = VARIAS;
        saida[atomic_inc(quantas)] = passa ? item : item | posicao << BITS_ITEM | SUSPEITA;
    }
}