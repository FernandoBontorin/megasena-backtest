//! O filtro de `motor` na placa de vídeo, por OpenCL.
//!
//! A OpenCL.dll é carregada só ao ligar a GPU. Sem ela, sem placa ou com
//! qualquer erro, quem chama continua na CPU, que dá o mesmo resultado.
//!
//! Para usar só parte da placa, ela descansa depois de cada execução pelo tempo
//! proporcional: a 25%, 3 ms parada para cada 1 ms de cálculo.

use crate::avaliacao::COMBINACOES;
use crate::motor::{posicao_tem_sequencia, tem_sequencia, Filtro, Tabela, TAMANHOS};
use crate::sorteio::BASES;
use opencl3::command_queue::CommandQueue;
use opencl3::context::Context;
use opencl3::device::{Device, CL_DEVICE_TYPE_GPU};
use opencl3::error_codes::ClError;
use opencl3::event::{Event, CL_COMPLETE};
use opencl3::kernel::{ExecuteKernel, Kernel};
use opencl3::memory::{Buffer, CL_MEM_READ_ONLY, CL_MEM_READ_WRITE};
use opencl3::program::Program;
use opencl3::types::{cl_uint, cl_ulong, CL_BLOCKING};
use std::collections::VecDeque;
use std::fmt::Write;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Seeds por execução na placa, uma potência de 2. Ela acompanha a velocidade
/// medida, para cada execução levar perto de `ALVO`: em uma placa rápida, várias
/// curtas a deixariam parada entre uma e outra, e em uma lenta as longas travariam
/// a tela. Em uma RTX 2070, dá 65 mil, o melhor valor medido nela.
const MENOR_EXECUCAO: u64 = 1 << 13;
const MAIOR_EXECUCAO: u64 = 1 << 21;
const ALVO: Duration = Duration::from_millis(6);
/// Execuções enviadas antes de esperar pela primeira, para a placa não ficar
/// parada enquanto a CPU prepara a próxima.
const EM_VOO: usize = 3;
/// Seeds por chamada de `trabalhar`.
pub const MAXIMO: u64 = 1 << 23;
/// Marca, na saída, uma seed que só passa se a sequência se confirmar.
const SUSPEITA: u32 = 1 << 31;
/// Bits do item na saída. Acima deles vem a posição suspeita, ou `VARIAS`.
const BITS_ITEM: u32 = 24;
const VARIAS: u32 = 63;
const GRUPO: usize = 128;
const PASSO: Duration = Duration::from_millis(1);

pub struct Gpu {
    pub nome: String,
    fila: CommandQueue,
    nucleo: Kernel,
    tabela: Buffer<cl_ulong>,
    sais: Buffer<cl_uint>,
    cortes: Buffer<cl_uint>,
    premios: Buffer<cl_ulong>,
    quantas: Buffer<cl_uint>,
    saida: Buffer<cl_uint>,
    /// Para conferir na CPU as seeds suspeitas.
    na_cpu: Tabela,
    execucao: u64,
    /// Até quando a placa descansa, se o uso for menor que 100%.
    descanso: Instant,
    // O contexto precisa existir enquanto os outros existirem.
    _contexto: Context,
}

impl Gpu {
    pub fn abrir(t: &Tabela) -> Result<Self, String> {
        let placa = escolher_placa()?;
        let nome = placa.name().map_err(erro)?.trim().to_string();
        let contexto = Context::from_device(&placa).map_err(erro)?;
        let fila = CommandQueue::create_default_with_properties(&contexto, 0, 0).map_err(erro)?;

        // Completa o último bloco com concursos vazios, que não somam nada.
        let n = t.sais.len().next_multiple_of(32);
        let mut mascaras = t.mascaras.clone();
        mascaras.resize(n * BASES, 0);
        let mut sais = t.sais.clone();
        sais.resize(n, 0);

        let opcoes = format!(
            "-cl-std=CL1.2 -DN={n}u -DK={BASES}u -DSUSPEITA={SUSPEITA}u \
             -DVARIAS={VARIAS}u -DBITS_ITEM={BITS_ITEM}"
        );
        let p = Program::create_and_build_from_source(&contexto, &fonte(t.sequencia), &opcoes)?;
        let nucleo = Kernel::create(&p, "filtrar").map_err(erro)?;

        // SAFETY: os tamanhos são os dos vetores, e as escritas são bloqueantes.
        unsafe {
            let leitura = |n| Buffer::<cl_uint>::create(&contexto, CL_MEM_READ_ONLY, n, null_mut());
            let escrita = |n| Buffer::<cl_uint>::create(&contexto, CL_MEM_READ_WRITE, n, null_mut());
            let mut tabela =
                Buffer::<cl_ulong>::create(&contexto, CL_MEM_READ_ONLY, mascaras.len(), null_mut())
                    .map_err(erro)?;
            let mut na_placa = leitura(n).map_err(erro)?;
            fila.enqueue_write_buffer(&mut tabela, CL_BLOCKING, 0, &mascaras, &[]).map_err(erro)?;
            fila.enqueue_write_buffer(&mut na_placa, CL_BLOCKING, 0, &sais, &[]).map_err(erro)?;
            Ok(Gpu {
                nome,
                nucleo,
                tabela,
                sais: na_placa,
                cortes: leitura(TAMANHOS + 1).map_err(erro)?,
                premios: Buffer::create(
                    &contexto,
                    CL_MEM_READ_ONLY,
                    TAMANHOS * COMBINACOES * 4,
                    null_mut(),
                )
                .map_err(erro)?,
                quantas: escrita(1).map_err(erro)?,
                // Cabe o lote inteiro, então nunca falta espaço.
                saida: escrita(MAXIMO as usize).map_err(erro)?,
                na_cpu: t.clone(),
                execucao: 1 << 15,
                descanso: Instant::now(),
                fila,
                _contexto: contexto,
            })
        }
    }

    /// O mesmo que `motor::filtrar`, só na placa.
    pub fn filtrar(&mut self, filtro: &Filtro, inicio: u64, fim: u64) -> Result<Vec<u64>, String> {
        let (mut seeds, _) = self.trabalhar(filtro, inicio, fim, &AtomicU64::new(inicio), 100)?;
        seeds.sort_unstable();
        Ok(seeds)
    }

    /// Filtra seeds tiradas de `seeds`, a fila de `motor::dividir`, até `fim`.
    /// `uso` vai de 1 a 100%. Devolve as que passaram e quantas avaliou.
    pub fn trabalhar(
        &mut self,
        filtro: &Filtro,
        inicio: u64,
        fim: u64,
        seeds: &AtomicU64,
        uso: u32,
    ) -> Result<(Vec<u64>, u64), String> {
        const { assert!(MAXIMO + GRUPO as u64 <= 1 << BITS_ITEM) };
        assert!(fim - inicio <= MAXIMO);
        let mut avaliadas = 0;
        // Tempo de cálculo, sem o descanso.
        let (relogio, mut calculando) = (Instant::now(), Duration::ZERO);
        // SAFETY: os argumentos seguem a assinatura do núcleo, `saida` comporta
        // uma entrada por item, e a fila executa em ordem.
        let passaram = unsafe {
            self.fila
                .enqueue_write_buffer(&mut self.cortes, CL_BLOCKING, 0, &filtro.cortes, &[])
                .map_err(erro)?;
            let premios = filtro.premios.as_flattened().as_flattened();
            self.fila
                .enqueue_write_buffer(&mut self.premios, CL_BLOCKING, 0, premios, &[])
                .map_err(erro)?;
            self.fila
                .enqueue_write_buffer(&mut self.quantas, CL_BLOCKING, 0, &[0], &[])
                .map_err(erro)?;
            let mut em_voo = VecDeque::new();
            // Enquanto descansa, os núcleos podem acabar com as seeds do lote.
            while self.descansar(|| seeds.load(Ordering::Relaxed) >= fim) {
                let a = seeds.fetch_add(self.execucao, Ordering::Relaxed);
                if a >= fim {
                    break;
                }
                let n = self.execucao.min(fim - a);
                avaliadas += n;
                let comeco = Instant::now();
                let evento = ExecuteKernel::new(&self.nucleo)
                    .set_arg(&inicio)
                    .set_arg(&self.tabela)
                    .set_arg(&self.sais)
                    .set_arg(&self.cortes)
                    .set_arg(&self.quantas)
                    .set_arg(&self.saida)
                    .set_arg(&self.premios)
                    .set_global_work_offset((a - inicio) as usize)
                    .set_global_work_size((n as usize).next_multiple_of(GRUPO))
                    .set_local_work_size(GRUPO)
                    .enqueue_nd_range(&self.fila)
                    .map_err(erro)?;
                self.fila.flush().map_err(erro)?;
                if uso < 100 {
                    esperar(&evento)?;
                    calculando += comeco.elapsed();
                    self.descanso = Instant::now() + comeco.elapsed() * (100 - uso) / uso;
                    continue;
                }
                em_voo.push_back(evento);
                if em_voo.len() == EM_VOO {
                    em_voo.pop_front().map_or(Ok(()), |e| esperar(&e))?;
                }
            }
            for e in &em_voo {
                esperar(e)?;
            }
            if uso == 100 {
                calculando = relogio.elapsed();
            }
            // Com poucas execuções, a medida seria quase só a espera.
            if avaliadas >= 4 * self.execucao {
                self.execucao = execucao_ideal(avaliadas as f64 / calculando.as_secs_f64());
            }
            let mut quantas = [0];
            self.fila
                .enqueue_read_buffer(&self.quantas, CL_BLOCKING, 0, &mut quantas, &[])
                .map_err(erro)?;
            let mut v = vec![0; quantas[0] as usize];
            if !v.is_empty() {
                self.fila
                    .enqueue_read_buffer(&self.saida, CL_BLOCKING, 0, &mut v, &[])
                    .map_err(erro)?;
            }
            v
        };
        // O último grupo pode passar do fim do lote.
        let passaram = passaram
            .into_iter()
            .map(|i| (inicio + u64::from(i & ((1 << BITS_ITEM) - 1)), i))
            .filter(|&(s, i)| {
                let posicao = i >> BITS_ITEM & 63;
                s < fim
                    && (i & SUSPEITA == 0
                        || (posicao == VARIAS || posicao_tem_sequencia(&self.na_cpu, s, posicao))
                            && tem_sequencia(&self.na_cpu, s))
            })
            .map(|(s, _)| s);
        Ok((passaram.collect(), avaliadas))
    }

    /// Espera o descanso acabar. Devolve `false` se não sobrou o que fazer.
    fn descansar(&self, acabou: impl Fn() -> bool) -> bool {
        while Instant::now() < self.descanso {
            if acabou() {
                return false;
            }
            std::thread::sleep(PASSO);
        }
        true
    }
}

/// A potência de 2 mais próxima do que a placa faz em `ALVO`.
fn execucao_ideal(por_segundo: f64) -> u64 {
    let seeds = (por_segundo * ALVO.as_secs_f64()).max(1.0);
    let potencia = seeds.log2().round() as u32;
    (1u64 << potencia.min(63)).clamp(MENOR_EXECUCAO, MAIOR_EXECUCAO)
}

/// Dorme até a placa terminar. A espera do driver da NVIDIA ocuparia um núcleo.
fn esperar(e: &Event) -> Result<(), String> {
    loop {
        let s = e.command_execution_status().map_err(erro)?.0;
        if s == CL_COMPLETE {
            return Ok(());
        }
        if s < 0 {
            return Err(erro(ClError(s)));
        }
        std::thread::sleep(PASSO);
    }
}

/// A placa dedicada mais rápida ou, sem nenhuma, a integrada.
fn escolher_placa() -> Result<Device, String> {
    let plataformas =
        opencl3::platform::get_platforms().map_err(|_| "OpenCL não encontrado".to_string())?;
    plataformas
        .iter()
        .flat_map(|p| p.get_devices(CL_DEVICE_TYPE_GPU).unwrap_or_default())
        .map(Device::new)
        .max_by_key(|d| {
            let dedicada = !d.host_unified_memory().unwrap_or(true);
            let unidades = u64::from(d.max_compute_units().unwrap_or(0));
            (dedicada, unidades * u64::from(d.max_clock_frequency().unwrap_or(0)))
        })
        .ok_or_else(|| "nenhuma placa de vídeo com OpenCL".into())
}

fn erro(e: ClError) -> String {
    format!("erro da placa de vídeo: {e}")
}

/// Completa motor.cl com o código que depende da sequência pedida.
///
/// Toda sequência de L concursos contém (L - 1) / 2 pares seguidos de concursos,
/// contando os pares sempre a partir do primeiro concurso. Procurar só pares
/// custa metade, e a CPU confere as poucas seeds que aparecem.
///
/// Cada nível guarda as posições que acertaram os últimos 1, 2, 4... pares, até
/// chegar na quantidade. `h{nível}_{d}` é o valor do nível `d` pares atrás.
fn fonte(sequencia: u32) -> String {
    let l = (sequencia - 1) / 2;
    let mut passos = Vec::new();
    let mut tem = 1;
    while tem < l {
        let passo = tem.min(l - tem);
        passos.push(passo);
        tem += passo;
    }
    let mut anteriores = String::new();
    for (i, passo) in passos.iter().enumerate() {
        for d in 1..=*passo {
            let _ = writeln!(anteriores, "ulong h{i}_{d} = 0;");
        }
    }
    let metade = |k: u32| {
        let mut s = "{\n".to_string();
        for j in 0..16 {
            let _ = writeln!(s, "ulong m{j} = acertos(a, b, i + {}, tabela, sais);", 16 * k + j);
        }
        let _ = writeln!(s, "SOMAR16(c{k})");
        for par in 0..8 {
            let _ = writeln!(s, "{{ ulong v0 = m{} & m{};", 2 * par, 2 * par + 1);
            for (i, passo) in passos.iter().enumerate() {
                let _ = writeln!(s, "ulong v{} = v{i} & h{i}_{passo};", i + 1);
                for d in (2..=*passo).rev() {
                    let _ = writeln!(s, "h{i}_{d} = h{i}_{};", d - 1);
                }
                let _ = writeln!(s, "h{i}_1 = v{i};");
            }
            // Uma sequência de 1 ou 2 pode não ter nenhum par: todas são suspeitas.
            let achadas = if l == 0 { "TODAS".into() } else { format!("v{}", passos.len()) };
            let _ = writeln!(s, "seguidos |= {achadas}; }}");
        }
        s + "}\n"
    };
    include_str!("motor.cl")
        .replace("//ANTERIORES", &anteriores)
        .replace("//METADE 0", &metade(0))
        .replace("//METADE 1", &metade(1))
}
#[cfg(test)]
mod testes {
    use super::*;
    use crate::motor::testes::{concursos, filtro, ALVOS};
    use crate::motor::{filtrar, MAIOR_SEQUENCIA};

    #[test]
    fn execucao_acompanha_a_velocidade_da_placa() {
        assert_eq!(execucao_ideal(10e6), 1 << 16);
        assert_eq!(execucao_ideal(40e6), 1 << 18);
        assert_eq!(execucao_ideal(0.0), MENOR_EXECUCAO);
        assert_eq!(execucao_ideal(1e12), MAIOR_EXECUCAO);
    }

    #[test]
    fn gpu_da_o_mesmo_resultado_da_cpu() {
        for (n, sequencias) in [(1000, vec![1, 2, 3, 4, 6, 9, 10, 17, MAIOR_SEQUENCIA]), (129, vec![4])] {
            let cs = concursos(n);
            for (i, s) in sequencias.into_iter().enumerate() {
                let c = filtro(&cs, 300, ALVOS[i % 4]);
                let t = Tabela::nova(&cs, s);
                let mut gpu = match Gpu::abrir(&t) {
                    Ok(g) => g,
                    Err(e) => return eprintln!("Teste da GPU pulado: {e}"),
                };
                // Mais de uma execução na placa, com tamanho quebrado.
                let (a, b) = (1 << 33, (1 << 33) + 70_001);
                let esperado = filtrar(&t, &c, a, b, 4);
                assert!(!esperado.is_empty());
                assert_eq!(gpu.filtrar(&c, a, b).unwrap(), esperado, "{n} {s}");
                assert!(gpu.filtrar(&c, a, a).unwrap().is_empty());
            }
        }
    }
}
