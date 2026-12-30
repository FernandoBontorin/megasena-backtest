//! O filtro de `motor` na placa de vídeo, por OpenCL.
//!
//! A OpenCL.dll é carregada só ao ligar a GPU. Sem ela, sem placa ou com
//! qualquer erro, quem chama continua na CPU, que dá o mesmo resultado.
//!
//! Para usar só parte da placa, ela descansa depois de cada execução pelo tempo
//! proporcional: a 25%, 3 ms parada para cada 1 ms de cálculo.

use crate::motor::{Cortes, Tabela, TAMANHOS};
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

/// Seeds por execução na placa: alguns milissegundos em uma placa dedicada,
/// para a tela não travar. Lotes maiores também são mais lentos, porque os
/// itens se espalham pela tabela e deixam de aproveitar o cache.
const EXECUCAO: u64 = 1 << 16;
/// Execuções enviadas antes de esperar pela primeira, para a placa não ficar
/// parada enquanto a CPU prepara a próxima.
const EM_VOO: usize = 3;
/// Seeds por chamada de `trabalhar`.
pub const MAXIMO: u64 = 1 << 22;
const GRUPO: usize = 64;
const PASSO: Duration = Duration::from_millis(1);

pub struct Gpu {
    pub nome: String,
    fila: CommandQueue,
    nucleo: Kernel,
    tabela: Buffer<cl_ulong>,
    sais: Buffer<cl_uint>,
    cortes: Buffer<cl_uint>,
    quantas: Buffer<cl_uint>,
    saida: Buffer<cl_uint>,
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
        let n = t.sais.len().next_multiple_of(16);
        let mut mascaras = t.mascaras.clone();
        mascaras.resize(n * BASES, 0);
        let mut sais = t.sais.clone();
        sais.resize(n, 0);

        let opcoes = format!("-cl-std=CL1.2 -DN={n}u -DK={BASES}u");
        let programa = Program::create_and_build_from_source(&contexto, &fonte(t.sequencia), &opcoes)?;
        let nucleo = Kernel::create(&programa, "filtrar").map_err(erro)?;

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
                quantas: escrita(1).map_err(erro)?,
                // Cabe o lote inteiro, então nunca falta espaço.
                saida: escrita(MAXIMO as usize).map_err(erro)?,
                descanso: Instant::now(),
                fila,
                _contexto: contexto,
            })
        }
    }

    /// O mesmo que `motor::filtrar`, só na placa.
    pub fn filtrar(&mut self, cortes: &Cortes, inicio: u64, fim: u64) -> Result<Vec<u64>, String> {
        let (mut seeds, _) = self.trabalhar(cortes, inicio, fim, &AtomicU64::new(inicio), 100)?;
        seeds.sort_unstable();
        Ok(seeds)
    }

    /// Filtra seeds tiradas de `seeds`, a fila de `motor::dividir`, até `fim`.
    /// `uso` vai de 1 a 100%. Devolve as que passaram e quantas avaliou.
    pub fn trabalhar(
        &mut self,
        cortes: &Cortes,
        inicio: u64,
        fim: u64,
        seeds: &AtomicU64,
        uso: u32,
    ) -> Result<(Vec<u64>, u64), String> {
        assert!(fim - inicio <= MAXIMO);
        let mut avaliadas = 0;
        // SAFETY: os argumentos seguem a assinatura do núcleo, `saida` comporta
        // uma entrada por item, e a fila executa em ordem.
        let passaram = unsafe {
            self.fila
                .enqueue_write_buffer(&mut self.cortes, CL_BLOCKING, 0, cortes, &[])
                .map_err(erro)?;
            self.fila
                .enqueue_write_buffer(&mut self.quantas, CL_BLOCKING, 0, &[0], &[])
                .map_err(erro)?;
            let mut em_voo = VecDeque::new();
            // Enquanto descansa, os núcleos podem acabar com as seeds do lote.
            while self.descansar(|| seeds.load(Ordering::Relaxed) >= fim) {
                let a = seeds.fetch_add(EXECUCAO, Ordering::Relaxed);
                if a >= fim {
                    break;
                }
                let n = EXECUCAO.min(fim - a);
                avaliadas += n;
                let comeco = Instant::now();
                let evento = ExecuteKernel::new(&self.nucleo)
                    .set_arg(&inicio)
                    .set_arg(&self.tabela)
                    .set_arg(&self.sais)
                    .set_arg(&self.cortes)
                    .set_arg(&self.quantas)
                    .set_arg(&self.saida)
                    .set_global_work_offset((a - inicio) as usize)
                    .set_global_work_size((n as usize).next_multiple_of(GRUPO))
                    .set_local_work_size(GRUPO)
                    .enqueue_nd_range(&self.fila)
                    .map_err(erro)?;
                self.fila.flush().map_err(erro)?;
                if uso < 100 {
                    esperar(&evento)?;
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
        let passaram = passaram.into_iter().map(|i| inicio + u64::from(i)).filter(|&s| s < fim);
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
/// `m0` a `m15` são os concursos do bloco, e `m_1`, `m_2`... os anteriores a
/// ele. Cada passo cria `s{passo}`: as posições que acertaram os últimos 3, 9,
/// 27... concursos, até chegar na sequência.
fn fonte(sequencia: u32) -> String {
    let l = sequencia as i32;
    let nome = |v: &str, j: i32| match j {
        0.. => format!("{v}{j}"),
        _ => format!("{v}_{}", -j),
    };
    let (mut anteriores, mut bloco, mut seguidos) = (String::new(), String::new(), String::new());
    for j in 0..16 {
        let _ = writeln!(bloco, "ulong m{j} = acertos(a, b, i + {j}, tabela, sais);");
    }
    for j in 1..l {
        let _ = writeln!(anteriores, "ulong m_{j} = 0;");
    }

    let mut passos = Vec::new();
    let mut tem = 1;
    while tem < l {
        let p = tem.min(l - tem);
        let q = tem.min(l - tem - p);
        passos.push((p, q));
        tem += p + q;
    }
    let mut v = "m".to_string();
    for (i, &(p, q)) in passos.iter().enumerate() {
        // Os passos seguintes ainda olham para trás.
        let falta: i32 = passos[i + 1..].iter().map(|(p, q)| p + q).sum();
        let novo = format!("s{i}x");
        for j in -falta..16 {
            let _ = write!(seguidos, "ulong {} = {} & {}", nome(&novo, j), nome(&v, j), nome(&v, j - p));
            if q > 0 {
                let _ = write!(seguidos, " & {}", nome(&v, j - p - q));
            }
            seguidos.push_str(";\n");
        }
        v = novo;
    }
    for j in 0..16 {
        let _ = writeln!(seguidos, "seguidos |= {};", nome(&v, j));
    }
    // Do mais antigo para o mais novo, para não perder os que ainda serão lidos.
    for j in (1..l).rev() {
        let _ = writeln!(seguidos, "m_{j} = {};", nome("m", 16 - j));
    }
    include_str!("motor.cl")
        .replace("//ANTERIORES", &anteriores)
        .replace("//BLOCO", &bloco)
        .replace("//SEQUENCIA", &seguidos)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::motor::testes::{concursos, cortes};
    use crate::motor::{filtrar, MAIOR_SEQUENCIA};

    #[test]
    fn gpu_da_o_mesmo_resultado_da_cpu() {
        for (n, sequencias) in [(1000, vec![1, 2, 3, 6, 10, 17, MAIOR_SEQUENCIA]), (129, vec![4])] {
            let cs = concursos(n);
            let c = cortes(&cs, 300);
            for s in sequencias {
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
