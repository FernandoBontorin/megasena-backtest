//! A função determinística: seed + concurso + posição = dezena.
//!
//! Há 128 embaralhamentos fixos das dezenas de 1 a 60. Para cada par (seed,
//! concurso), um hash escolhe um deles e um giro de 0 a 59 posições. Cada
//! dezena aparece uma única vez, então qualquer conjunto de posições forma um
//! bilhete válido.
//!
//! Escolher em vez de embaralhar permite preparar uma tabela por concurso, e
//! avaliar uma seed com uma leitura e um giro de bits por concurso (`motor`).
//!
//! Mudar qualquer coisa aqui muda o resultado de todas as seeds já salvas.
//! Nesse caso, aumente `VERSAO`. O mesmo hash está em `motor.cl`.

pub const VERSAO: u32 = 2;
pub const POSICOES: usize = 60;
/// Quantidade de embaralhamentos fixos. É uma potência de 2.
pub const BASES: usize = 128;
/// Os 60 bits das posições.
pub const TODAS: u64 = (1 << POSICOES) - 1;

const GAMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// `BASE[k][d]`: a posição da dezena d + 1 no embaralhamento k.
pub static BASE: [[u8; POSICOES]; BASES] = embaralhar();

const fn misturar(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Fisher-Yates com SplitMix64, calculado na compilação.
const fn embaralhar() -> [[u8; POSICOES]; BASES] {
    let mut bases = [[0; POSICOES]; BASES];
    let mut estado = 0x4D45_4741_5345_4E41u64;
    let mut k = 0;
    while k < BASES {
        let mut i = 0;
        while i < POSICOES {
            bases[k][i] = i as u8;
            i += 1;
        }
        i = POSICOES - 1;
        while i > 0 {
            estado = estado.wrapping_add(GAMA);
            let j = (((misturar(estado) >> 32) * (i as u64 + 1)) >> 32) as usize;
            let x = bases[k][i];
            bases[k][i] = bases[k][j];
            bases[k][j] = x;
            i -= 1;
        }
        k += 1;
    }
    bases
}

/// As duas metades da chave de uma seed. Seeds diferentes têm chaves diferentes.
#[inline(always)]
pub fn chave(seed: u64) -> (u32, u32) {
    let z = misturar(seed.wrapping_add(GAMA));
    (z as u32, (z >> 32) as u32)
}

/// A parte do hash que só depende do concurso.
#[inline(always)]
pub fn sal(concurso: u32) -> u32 {
    concurso.wrapping_mul(0x9E37_79B9)
}

/// O embaralhamento (0 a 127) e o giro (0 a 59) de um concurso.
#[inline(always)]
pub fn escolher((a, b): (u32, u32), sal: u32) -> (usize, u32) {
    let mut x = a.wrapping_add(sal);
    x = (x ^ (x >> 16)).wrapping_mul(0x85EB_CA6B) ^ b;
    x = (x ^ (x >> 13)).wrapping_mul(0xC2B2_AE35);
    x ^= x >> 16;
    (x as usize % BASES, ((x >> 8) * POSICOES as u32) >> 24)
}

/// Para cada dezena (índice 0 = dezena 1), a posição (0 a 59) em que ela cai.
#[inline]
pub fn posicao_das_dezenas(seed: u64, concurso: u32) -> [u8; POSICOES] {
    let (k, giro) = escolher(chave(seed), sal(concurso));
    BASE[k].map(|p| (p + giro as u8) % POSICOES as u8)
}
/// As 60 dezenas na ordem das posições.
pub fn dezenas_por_posicao(seed: u64, concurso: u32) -> [u8; POSICOES] {
    let mut dezenas = [0; POSICOES];
    for (d, &p) in posicao_das_dezenas(seed, concurso).iter().enumerate() {
        dezenas[p as usize] = d as u8 + 1;
    }
    dezenas
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cada_posicao_tem_uma_dezena_diferente() {
        for seed in 0..200 {
            let mut d = dezenas_por_posicao(seed, 3100);
            d.sort_unstable();
            assert!(d.iter().enumerate().all(|(i, &x)| x as usize == i + 1));
        }
    }

    #[test]
    fn valores_nunca_mudam_entre_versoes() {
        assert_eq!(
            dezenas_por_posicao(42, 3100)[..10],
            [19, 38, 60, 54, 10, 14, 11, 16, 22, 5],
        );
    }

    #[test]
    fn seed_e_concurso_mudam_o_resultado() {
        let a = dezenas_por_posicao(1, 1);
        assert_eq!(a, dezenas_por_posicao(1, 1));
        assert_ne!(a, dezenas_por_posicao(2, 1));
        assert_ne!(a, dezenas_por_posicao(1, 2));
    }

    #[test]
    fn distribuicao_uniforme() {
        // Cada dezena deve cair em cada posição em cerca de 1/60 dos casos.
        let n = 60_000u32;
        let mut contagem = vec![[0u32; POSICOES]; POSICOES];
        for i in 0..n {
            let p = posicao_das_dezenas(u64::from(i / 300), i % 300);
            for d in 0..POSICOES {
                contagem[d][p[d] as usize] += 1;
            }
        }
        let esperado = f64::from(n) / 60.0;
        let qui2: f64 = contagem
            .iter()
            .flatten()
            .map(|&c| (f64::from(c) - esperado).powi(2) / esperado)
            .sum();
        // 59 x 59 = 3481 graus de liberdade, desvio padrão de cerca de 83.
        assert!((3481.0 - 420.0..3481.0 + 420.0).contains(&qui2), "{qui2}");
    }
}
