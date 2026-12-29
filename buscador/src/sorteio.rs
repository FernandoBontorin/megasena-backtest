//! A função determinística: seed + concurso + posição = dezena.
//!
//! Para cada par (seed, concurso) as dezenas de 1 a 60 são embaralhadas nas 60
//! posições. Cada dezena aparece uma única vez, então qualquer conjunto de
//! posições forma um bilhete válido.
//!
//! Mudar qualquer coisa aqui muda o resultado de todas as seeds já salvas.
//! Nesse caso, aumente `VERSAO`.

pub const VERSAO: u32 = 1;
pub const POSICOES: usize = 60;

const GAMA: u64 = 0x9E37_79B9_7F4A_7C15;

#[inline(always)]
fn misturar(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Para cada dezena (índice 0 = dezena 1), a posição (0 a 59) em que ela cai.
#[inline]
pub fn posicao_das_dezenas(seed: u64, concurso: u32) -> [u8; POSICOES] {
    let mut estado = misturar(misturar(seed.wrapping_add(GAMA)) ^ u64::from(concurso));
    let mut posicoes: [u8; POSICOES] = std::array::from_fn(|i| i as u8);
    let mut sorteio = 0u64;
    // Fisher-Yates. Cada saída de 64 bits (SplitMix64) rende dois sorteios.
    for i in (1..POSICOES).rev() {
        if i % 2 == 1 {
            estado = estado.wrapping_add(GAMA);
            sorteio = misturar(estado);
        } else {
            sorteio >>= 32;
        }
        let j = ((sorteio & 0xFFFF_FFFF) * (i as u64 + 1)) >> 32;
        posicoes.swap(i, j as usize);
    }
    posicoes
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
            [31, 2, 24, 29, 5, 50, 46, 23, 25, 48],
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
