//! P3（media viewer 要不要拆进程）判定用微基准。
//!
//! 分两段，都只用标准库 + 本仓库 crate，不引额外依赖：
//!
//! 1. 控制面 in-process 往返（tdeeeg-ipc）：1 KB / 100 KB / 1 MB / 8 MB 四种 payload，
//!    各跑 1000 / 100 / 20 次。每次往返 = 构造请求帧（一次 payload 拷贝）→ send → recv →
//!    构造回显帧（移动 payload，不再拷贝）→ send → recv，所以「单次往返 µs」含一次拷贝
//!    与两次通道投递（回显帧的 Vec 是 move 进去的，不是 clone）。
//!    需要 --features dual-process（tdeeeg-ipc 是 optional 依赖）。
//! 2. 数据面帧环（tdeeeg-shm 的三槽 seqlock 环）：1600x900 RGBA = 5,760,000 字节/帧，
//!    测 Publisher::publish 与 Consumer::latest 的耗时（latest 含一次 5.76 MB 拷贝），
//!    再跑一小段并发生产/消费，给出「能推多少 MB/s」与丢帧（latest 返回 None）比例。
//!
//! 运行方式（必须 release：debug 的拷贝/帧耗时会被未优化代码放大数倍）：
//!
//!   cargo run --release --example ipc_bench --features dual-process
//!
//! 只要 shm 段、不要控制面往返时可以不打开 feature：
//!
//!   cargo run --release --example ipc_bench
//!
//! 数字是「本机 + 本提交」的一次采样，不是性能承诺；结论落点见
//! docs/multiprocess/08-p3-media-decision.md。

use std::time::{Duration, Instant};

/// 控制面往返的 payload 档位（名字只用于打印）。
const PAYLOAD_SIZES: [(&str, usize); 4] = [
    ("1 KB", 1 << 10),
    ("100 KB", 100 << 10),
    ("1 MB", 1 << 20),
    ("8 MB", 8 << 20),
];

/// 每档 payload 各跑的迭代次数。
const ITERATIONS: [usize; 3] = [1000, 100, 20];

/// 视频帧几何：1600x900 RGBA = 5,760,000 字节（与 1080p 同量级）。
const FRAME_WIDTH: u32 = 1600;
const FRAME_HEIGHT: u32 = 900;
const FRAME_PIXEL_BYTES: usize = (FRAME_WIDTH as usize) * (FRAME_HEIGHT as usize) * 4;

fn main() {
    println!("tdeeeg 双进程数据面微基准（P3 media 判定）");
    println!(
        "host={} arch={} debug_assertions={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        cfg!(debug_assertions)
    );
    if cfg!(debug_assertions) {
        println!("!! 这是 debug 构建：拷贝与帧耗时会被未优化代码放大，请用 --release 重跑");
    }
    println!();

    bench_memcpy_baseline();

    #[cfg(feature = "dual-process")]
    bench_ipc_roundtrip();
    #[cfg(not(feature = "dual-process"))]
    println!(
        "!! 未启用 dual-process，跳过控制面往返段：cargo run --release --example ipc_bench --features dual-process\n"
    );

    shm_bench::report();
}

fn micros(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e6
}

/// 排序后的分位数（入参必须已升序）。
fn percentile(sorted: &[Duration], ratio: f64) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let last = sorted.len() - 1;
    let index = ((last as f64) * ratio).round() as usize;
    sorted[index.min(last)]
}

fn summarize(samples: &[Duration]) -> (Duration, Duration, Duration) {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    (
        percentile(&sorted, 0.50),
        percentile(&sorted, 0.95),
        percentile(&sorted, 0.99),
    )
}

/// 纯拷贝基线：分配+拷贝 与 复用缓冲拷贝 两行，用于把「分配/清零」的成本从「拷贝」里分出来。
///
/// 第二行是判读数据面数字的关键：Consumer::latest 每次 vec![0u8; len] 先清零再覆盖，
/// 等于同一块字节被写两遍；复用缓冲能省掉一半，两行的差就是每帧分配代价。
fn bench_memcpy_baseline() {
    println!("=== 0. 纯拷贝基线（同尺寸同次数；对照下面两段传输数字） ===");
    println!(
        "{:<8} {:>6} {:>12} {:>12} {:>14}",
        "payload", "iters", "中位 µs", "p95 µs", "吞吐 MB/s"
    );
    for (label, size) in PAYLOAD_SIZES {
        let template = vec![0x5A_u8; size];
        for iters in ITERATIONS {
            let mut samples = Vec::with_capacity(iters);
            let started_all = Instant::now();
            for _ in 0..iters {
                let started = Instant::now();
                let copy = template.to_vec();
                samples.push(started.elapsed());
                std::hint::black_box(&copy);
            }
            let total = started_all.elapsed().as_secs_f64();
            let (p50, p95, _) = summarize(&samples);
            println!(
                "alloc+copy {:<11} {:>6} {:>12.2} {:>12.2} {:>14.0}",
                label,
                iters,
                micros(p50),
                micros(p95),
                (size as f64 * iters as f64) / total / (1024.0 * 1024.0)
            );

            // 复用预分配缓冲（不重新分配、不清零）：这才是「拷贝本身」的成本。
            let mut reused = vec![0u8; size];
            let mut reused_samples = Vec::with_capacity(iters);
            let reused_started = Instant::now();
            for _ in 0..iters {
                let started = Instant::now();
                reused.copy_from_slice(&template);
                reused_samples.push(started.elapsed());
                std::hint::black_box(&reused);
            }
            let reused_total = reused_started.elapsed().as_secs_f64();
            let (reused_p50, reused_p95, _) = summarize(&reused_samples);
            println!(
                "reuse+copy {:<11} {:>6} {:>12.2} {:>12.2} {:>14.0}",
                label,
                iters,
                micros(reused_p50),
                micros(reused_p95),
                (size as f64 * iters as f64) / reused_total / (1024.0 * 1024.0)
            );
        }
    }
    println!();
}

/// 控制面往返：构造 → send → recv → 构造回显 → send → recv。
#[cfg(feature = "dual-process")]
fn bench_ipc_roundtrip() {
    use tdeeeg_ipc::message::{KIND_PONG, KIND_REQUEST};
    use tdeeeg_ipc::{pair, Frame, Transport};

    println!("=== 1. 控制面 in-process 往返（tdeeeg-ipc；1 次 payload 拷贝 + 2 次通道投递） ===");
    println!(
        "{:<8} {:>6} {:>12} {:>12} {:>14} {:>18}",
        "payload", "iters", "中位往返 µs", "p95 往返 µs", "单程吞吐 MB/s", "占 16.7ms 帧预算"
    );

    for (label, size) in PAYLOAD_SIZES {
        let template = vec![0x5A_u8; size];
        for iters in ITERATIONS {
            let (ui, core) = pair();
            // 预热：让 mpsc 通道与分配器进入稳态。
            for warmup in 0..iters.min(3) {
                let request =
                    Frame::new(KIND_REQUEST, warmup as u32, template.clone()).expect("构造请求帧");
                ui.send(request).expect("发送请求帧");
                let received = core.recv().expect("接收请求帧");
                let response =
                    Frame::new(KIND_PONG, warmup as u32, received.payload).expect("构造回显帧");
                core.send(response).expect("发送回显帧");
                let _ = ui.recv().expect("接收回显帧");
            }

            let mut samples = Vec::with_capacity(iters);
            let started_all = Instant::now();
            for iteration in 0..iters {
                let request_id = iteration as u32;
                let started = Instant::now();

                let request =
                    Frame::new(KIND_REQUEST, request_id, template.clone()).expect("构造请求帧");
                ui.send(request).expect("发送请求帧");
                let received = core.recv().expect("接收请求帧");
                let response =
                    Frame::new(KIND_PONG, request_id, received.payload).expect("构造回显帧");
                core.send(response).expect("发送回显帧");
                let echoed = ui.recv().expect("接收回显帧");

                samples.push(started.elapsed());
                std::hint::black_box(echoed.payload.len());
            }
            let total = started_all.elapsed().as_secs_f64();
            let (p50, p95, _) = summarize(&samples);
            println!(
                "{:<8} {:>6} {:>12.2} {:>12.2} {:>14.0} {:>17.1}%",
                label,
                iters,
                micros(p50),
                micros(p95),
                (size as f64 * iters as f64) / total / (1024.0 * 1024.0),
                // 一次往返占 60 fps 单帧预算（16.67 ms）的百分比；>100% 说明单帧就爆预算。
                micros(p50) / 16666.7 * 100.0
            );
        }
    }
    println!();
}

/// 共享内存帧环：publish / latest（都是 1600x900 RGBA 的整帧）。
mod shm_bench {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use tdeeeg_shm::{Consumer, Publisher, Segment, SegmentConfig};

    use super::{micros, summarize, FRAME_HEIGHT, FRAME_PIXEL_BYTES, FRAME_WIDTH};

    /// 单线程确定性段的迭代次数（一次 = 一整帧 5.76 MB 的写入或读出）。
    const FRAME_ITERATIONS: usize = 200;
    /// 并发段（生产者线程 + 消费者线程）的采样时长。
    const CONCURRENT_WINDOW: Duration = Duration::from_millis(1500);

    /// 临时段文件路径；Drop 时删除（必须先 unmap 再删，所以 Segment 先于本守卫释放）。
    struct TempSegmentPath {
        path: PathBuf,
    }

    impl TempSegmentPath {
        fn new() -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "tdeeeg-ipc-bench-{}-{nanos}.shm",
                std::process::id()
            ));
            Self { path }
        }
    }

    impl Drop for TempSegmentPath {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    pub fn report() {
        println!(
            "=== 2. 共享内存帧环 publish / latest（tdeeeg-shm，{}x{} RGBA = {} 字节/帧） ===",
            FRAME_WIDTH, FRAME_HEIGHT, FRAME_PIXEL_BYTES
        );
        match run() {
            Ok(()) => {}
            Err(reason) => println!("!! 帧环基准失败：{reason}"),
        }
        println!();
    }

    fn run() -> Result<(), String> {
        let path_guard = TempSegmentPath::new();
        let config = SegmentConfig {
            frame_pixel_bytes: FRAME_PIXEL_BYTES as u32,
            arena_slots: 0,
            arena_slot_bytes: 0,
        };
        // 生产者映射 = Segment::create，消费者映射 = Segment::open 同一文件（同进程模拟两进程）。
        let producer_segment =
            Segment::create(&path_guard.path, config, 1).map_err(|error| error.to_string())?;
        let consumer_segment =
            Segment::open(&path_guard.path).map_err(|error| error.to_string())?;
        let pid = std::process::id();
        let publisher = Publisher::new(&producer_segment, pid);
        let consumer = Consumer::new(&consumer_segment, pid);

        let pixels = vec![0xA5_u8; FRAME_PIXEL_BYTES];
        let frame_mb = FRAME_PIXEL_BYTES as f64 / (1024.0 * 1024.0);

        // 预热：建段后第一帧固定落槽 0，先跑几帧把 page fault 摊掉。
        for _ in 0..5 {
            publisher
                .publish(&pixels)
                .map_err(|error| error.to_string())?;
        }

        let mut publish_samples = Vec::with_capacity(FRAME_ITERATIONS);
        let publish_started = Instant::now();
        for _ in 0..FRAME_ITERATIONS {
            let started = Instant::now();
            publisher
                .publish(&pixels)
                .map_err(|error| error.to_string())?;
            publish_samples.push(started.elapsed());
        }
        let publish_total = publish_started.elapsed().as_secs_f64();

        let mut latest_samples = Vec::with_capacity(FRAME_ITERATIONS);
        let mut latest_misses = 0usize;
        let latest_started = Instant::now();
        for _ in 0..FRAME_ITERATIONS {
            let started = Instant::now();
            match consumer.latest() {
                Some(frame) => {
                    latest_samples.push(started.elapsed());
                    std::hint::black_box(frame.pixels.len());
                }
                None => latest_misses += 1,
            }
        }
        let latest_total = latest_started.elapsed().as_secs_f64();

        let (publish_p50, publish_p95, _) = summarize(&publish_samples);
        let (latest_p50, latest_p95, _) = summarize(&latest_samples);
        let publish_mbps = (FRAME_PIXEL_BYTES as f64 * FRAME_ITERATIONS as f64)
            / publish_total
            / (1024.0 * 1024.0);
        let latest_mbps =
            (FRAME_PIXEL_BYTES as f64 * FRAME_ITERATIONS as f64) / latest_total / (1024.0 * 1024.0);

        println!(
            "{:<28} {:>12} {:>12} {:>14}",
            "操作（单线程）", "中位 µs", "p95 µs", "吞吐 MB/s"
        );
        println!(
            "{:<28} {:>12.1} {:>12.1} {:>14.0}",
            "publish（写槽 + 发布）",
            micros(publish_p50),
            micros(publish_p95),
            publish_mbps
        );
        println!(
            "{:<28} {:>12.1} {:>12.1} {:>14.0}",
            "latest（含 5.76MB 拷贝）",
            micros(latest_p50),
            micros(latest_p95),
            latest_mbps
        );
        println!(
            "latest 空读（撕裂/无新帧）{latest_misses}/{} 次",
            FRAME_ITERATIONS
        );
        println!(
            "按 24 fps 折算：publish 占 {:.1}% + latest 占 {:.1}% 的 41.7 ms 帧预算",
            micros(publish_p50) / 41666.7 * 100.0,
            micros(latest_p50) / 41666.7 * 100.0
        );
        println!(
            "按 30 fps 折算：publish 占 {:.1}% + latest 占 {:.1}% 的 33.3 ms 帧预算",
            micros(publish_p50) / 33333.3 * 100.0,
            micros(latest_p50) / 33333.3 * 100.0
        );
        println!();

        // 并发段：一个线程全速 publish，另一个线程全速 latest，量「能推多快 + 丢帧比例」。
        let stop = Arc::new(AtomicBool::new(false));
        let published = Arc::new(AtomicU64::new(0));
        let consumed = Arc::new(AtomicU64::new(0));
        let empty_reads = Arc::new(AtomicU64::new(0));

        std::thread::scope(|scope| {
            let producer_stop = Arc::clone(&stop);
            let producer_counter = Arc::clone(&published);
            let producer_pixels = &pixels;
            let producer = &publisher;
            scope.spawn(move || {
                while !producer_stop.load(Ordering::Relaxed) {
                    if producer.publish(producer_pixels).is_err() {
                        break;
                    }
                    producer_counter.fetch_add(1, Ordering::Relaxed);
                }
            });

            let consumer_stop = Arc::clone(&stop);
            let consumer_counter = Arc::clone(&consumed);
            let consumer_empty = Arc::clone(&empty_reads);
            let reader = &consumer;
            scope.spawn(move || {
                while !consumer_stop.load(Ordering::Relaxed) {
                    match reader.latest() {
                        Some(frame) => {
                            std::hint::black_box(frame.pixels.len());
                            consumer_counter.fetch_add(1, Ordering::Relaxed);
                        }
                        None => {
                            consumer_empty.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            });

            std::thread::sleep(CONCURRENT_WINDOW);
            stop.store(true, Ordering::Relaxed);
        });

        let window_seconds = CONCURRENT_WINDOW.as_secs_f64();
        let publish_count = published.load(Ordering::Relaxed);
        let consume_count = consumed.load(Ordering::Relaxed);
        let empty_count = empty_reads.load(Ordering::Relaxed);
        let publish_rate = publish_count as f64 / window_seconds;
        let consume_rate = consume_count as f64 / window_seconds;
        let empty_ratio = if consume_count + empty_count == 0 {
            0.0
        } else {
            empty_count as f64 / (consume_count + empty_count) as f64 * 100.0
        };

        println!(
            "=== 3. 并发生产/消费（{} ms，两线程各占一个核） ===",
            CONCURRENT_WINDOW.as_millis()
        );
        println!(
            "publish {:.0} 次：{:.0} 帧每秒 / {:.0} MB/s",
            publish_count as f64,
            publish_rate,
            publish_rate * frame_mb
        );
        println!(
            "latest  {:.0} 次：{:.0} 帧每秒 / {:.0} MB/s；空读 {:.1}%（撕裂或追不上生产）",
            consume_count as f64,
            consume_rate,
            consume_rate * frame_mb,
            empty_ratio
        );
        println!(
            "生产者领先消费者 {:.1}x：帧环是 latest-wins，落后方只丢帧、不排队",
            if consume_rate > 0.0 {
                publish_rate / consume_rate
            } else {
                f64::INFINITY
            }
        );

        // 真实帧率对照：生产者按 24 fps 节流，消费者 1 kHz 轮询。
        // 用来把上面「全速压测」的数字翻译成「播放时到底会不会撕裂」：
        // 三槽环给消费者约 2 个帧周期（24 fps 下 83 ms）的拷贝窗口。
        let paced_stop = Arc::new(AtomicBool::new(false));
        let paced_published = Arc::new(AtomicU64::new(0));
        let paced_new_frames = Arc::new(AtomicU64::new(0));
        let paced_reads = Arc::new(AtomicU64::new(0));
        let paced_empty = Arc::new(AtomicU64::new(0));
        let frame_interval = Duration::from_micros(41_667);

        std::thread::scope(|scope| {
            let producer_stop = Arc::clone(&paced_stop);
            let producer_counter = Arc::clone(&paced_published);
            let producer_pixels = &pixels;
            let producer = &publisher;
            scope.spawn(move || {
                let origin = Instant::now();
                let mut frame_index: u32 = 0;
                while !producer_stop.load(Ordering::Relaxed) {
                    if producer.publish(producer_pixels).is_err() {
                        break;
                    }
                    producer_counter.fetch_add(1, Ordering::Relaxed);
                    frame_index += 1;
                    let deadline = origin + frame_interval * frame_index;
                    let now = Instant::now();
                    if deadline > now {
                        std::thread::sleep(deadline - now);
                    }
                }
            });

            let consumer_stop = Arc::clone(&paced_stop);
            let new_counter = Arc::clone(&paced_new_frames);
            let read_counter = Arc::clone(&paced_reads);
            let empty_counter = Arc::clone(&paced_empty);
            let reader = &consumer;
            scope.spawn(move || {
                let mut last_seq = 0u64;
                while !consumer_stop.load(Ordering::Relaxed) {
                    match reader.latest() {
                        Some(frame) => {
                            std::hint::black_box(frame.pixels.len());
                            read_counter.fetch_add(1, Ordering::Relaxed);
                            if frame.seq != last_seq {
                                last_seq = frame.seq;
                                new_counter.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        None => {
                            read_counter.fetch_add(1, Ordering::Relaxed);
                            empty_counter.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            });

            std::thread::sleep(CONCURRENT_WINDOW);
            paced_stop.store(true, Ordering::Relaxed);
        });

        let paced_produced = paced_published.load(Ordering::Relaxed);
        let paced_new = paced_new_frames.load(Ordering::Relaxed);
        let paced_read_total = paced_reads.load(Ordering::Relaxed);
        let paced_empty_total = paced_empty.load(Ordering::Relaxed);
        let paced_empty_ratio = if paced_read_total == 0 {
            0.0
        } else {
            paced_empty_total as f64 / paced_read_total as f64 * 100.0
        };

        println!();
        println!(
            "=== 4. 真实帧率对照（生产者 24 fps 节流，消费者 1 ms 轮询，{} ms） ===",
            CONCURRENT_WINDOW.as_millis()
        );
        println!(
            "生产者 publish {paced_produced} 帧；消费者读到 {paced_new} 个新帧；空读 {paced_empty_total}/{paced_read_total}（{paced_empty_ratio:.1}%，即撕裂/无新帧）"
        );
        println!(
            "结论口径：latest 的单次拷贝 {:.1} ms 必须远小于 2 个帧周期（24 fps = 83.3 ms）；上面这行就是该判据的实测。",
            micros(latest_p50) / 1000.0
        );

        // 析构顺序由声明顺序保证：消费者 / 生产者 / 消费者映射 / 生产者映射 / 段文件守卫，
        // 反序释放 => 先解引用（Publisher 借用 Segment）再 unmap，最后才删文件。
        Ok(())
    }
}
