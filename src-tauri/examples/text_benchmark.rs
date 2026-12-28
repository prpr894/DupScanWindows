use dupscan::{scan, Control, Disk, Kind, Mode, Options};
use std::{
    collections::BTreeSet,
    fs,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

// Large pool of common Chinese characters (~1,000+ chars) so distinct novels have
// realistic vocabulary diversity instead of repeating 8 fixed words.
const CJK_POOL: &str = "\
的一是在不了有和人这中大为上个国我以要他时来用们生到作地于出就分对成会可主发年动同工也能下过子说产种面而方后多定行学法所民得经十三之进着等部度家电力里如水化高自二理起小物现实加量都两体制机当使点从业本去把性好应开它合还因由其些然前外天政四日那社义事平形相全表间样与关各重新线内数正心反你明看原又么利比或但质气第向道命此变条只没结解问意建月公无系军很情者最立代想已通并提直题党程展五果料象员革位入常文总次品式活设及管特件长求老头基资边流路级少图山统接知较将组见计别她手角期根论运农指几九区强放决西被干做必战先回则任取据处队南给色光门即保治北造百规热领七海口东导器压志世金增争济阶油思术极交受联什认六共权收证改清己美再采转更单风切打白教速花带安场身车例真务具万每目至达走积示议声报斗完类八离华名确才科张信马节话米整空元况今集温传土许步群广石记需段研界拉林律叫且究观越织装影算低持音众书布复容儿须际商非验连断深难近矿千周委素技备半办青省列习响约支般史感劳便团往酸历市克何除消构府称太准精值号率族维划选标写存候毛亲快效斯院查江型眼王按格养易置派层片始却专状育厂京识适属圆包火住调满县局照参红细引听该铁价严龙飞\
剑云风雷雪霜雾雨火光影星辰日月天地乾坤玄黄阴阳山河湖海峰谷渊崖城池宫殿楼阁宗门堂口帮派府邸庭院石阶木门青砖黛瓦红灯玉简丹药灵石宝器阵法符箓禁制傀儡妖兽魔修仙尊道祖圣人宗主长老弟子散修江湖侠客刀枪戟斧弓箭盾甲衣袍靴帽发簪玉佩戒指腰带书卷竹简笔墨纸砚茶杯酒壶琴瑟箫笛钟鼓棋盘\
沉寂安静喧嚣冷冽炽热温柔凛冽锐利厚重轻盈急速缓慢悠扬低沉嘶吼怒喝轻笑微皱凝望转身踏步掠空疾驰坠落碰撞碎裂绽放涌动凝聚消散潜入退后阻挡闪避挥斩劈落刺穿横扫笼罩弥漫闪烁摇曳映照倾泻奔腾呼啸咆哮颤抖\
心神意志念头气息血脉骨肉经脉丹田识海灵魂神识修为境界瓶颈感悟突破觉醒传承记忆往事恩怨情仇师徒父子兄妹朋友敌手宿命机缘气运劫难考验危机陷阱阴谋诡计试探联手背叛承诺誓言\
林尘苏晴叶凡陆雪萧炎顾言白露沈舟楚辞江寒柳青莫邪秦风慕容唐三韩立白小纯孟浩方源王林周元陈平安宁缺叶轻眉";

const CLICHES: &[&str] = &[
    "说道",
    "不由得",
    "点了点头",
    "微微一笑",
    "沉声道",
    "眉头微皱",
    "叹了口气",
    "心中一动",
    "没有想到",
    "不知道",
    "这个时候",
    "一瞬间",
    "深吸一口气",
    "缓缓开口",
    "转过头去",
    "冷哼一声",
];

fn make_rng(seed: usize) -> impl FnMut() -> usize {
    let mut x = (seed as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x517c_c1b7_2722_0a95;
    move || {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (x >> 33) as usize
    }
}

fn build_novel(seed: usize, paragraphs: usize, cliche_heavy: bool) -> String {
    let chars: Vec<char> = CJK_POOL.chars().collect();
    let mut next = make_rng(seed);
    let mut s = String::with_capacity(paragraphs * 120);
    for p in 0..paragraphs {
        s.push_str(&format!("第{}章 ", p + 1));
        for _ in 0..3 {
            let word_count = if cliche_heavy { 5 } else { 8 };
            for _ in 0..word_count {
                if (cliche_heavy && next().is_multiple_of(3)) || next().is_multiple_of(10) {
                    s.push_str(CLICHES[next() % CLICHES.len()]);
                } else {
                    let len = 2 + (next() % 3);
                    for _ in 0..len {
                        s.push(chars[next() % chars.len()]);
                    }
                }
            }
            s.push('，');
        }
        s.push('。');
        s.push('\n');
    }
    s
}

fn main() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join(".sandbox_testdata")
        .join("runs")
        .join(format!("text-bench-{stamp}"));
    let corpus = root.join("novels");
    fs::create_dir_all(&corpus).unwrap();

    let mut expected = BTreeSet::new();
    let gen_start = Instant::now();

    // 1) 4,000 short novels (~1.5 KB each, 400 exact copies + 100 near-duplicates)
    for i in 0..4000usize {
        let text = build_novel(i + 1, 10, false);
        fs::write(corpus.join(format!("short-{i:05}.txt")), &text).unwrap();
        if i < 400 {
            fs::write(corpus.join(format!("short-dup-{i:05}.txt")), &text).unwrap();
            expected.insert((format!("short-{i:05}.txt"), format!("short-dup-{i:05}.txt")));
        } else if i < 500 {
            let alt = format!("【广告】\n{text}");
            fs::write(corpus.join(format!("short-near-{i:05}.txt")), alt).unwrap();
            expected.insert((
                format!("short-{i:05}.txt"),
                format!("short-near-{i:05}.txt"),
            ));
        }
    }

    // 2) 1,000 medium novels (~36 KB each, 200 exact copies + 100 near-duplicates)
    for i in 0..1000usize {
        let text = build_novel(10_000 + i, 240, false);
        fs::write(corpus.join(format!("med-{i:05}.txt")), &text).unwrap();
        if i < 200 {
            fs::write(corpus.join(format!("med-dup-{i:05}.txt")), &text).unwrap();
            expected.insert((format!("med-{i:05}.txt"), format!("med-dup-{i:05}.txt")));
        } else if i < 300 {
            let alt = format!("【站外推广头】\n{text}\n【求推荐求月票】");
            fs::write(corpus.join(format!("med-near-{i:05}.txt")), alt).unwrap();
            expected.insert((format!("med-{i:05}.txt"), format!("med-near-{i:05}.txt")));
        }
    }

    // 3) 20 large novels (~4 MiB each, 5 exact copies + 5 ad-wrapped/edited versions)
    for i in 0..20usize {
        let text = build_novel(50_000 + i, 26_000, false);
        fs::write(corpus.join(format!("big-{i:02}.txt")), &text).unwrap();
        if i < 5 {
            fs::write(corpus.join(format!("big-dup-{i:02}.txt")), &text).unwrap();
            expected.insert((format!("big-{i:02}.txt"), format!("big-dup-{i:02}.txt")));
        } else if i < 10 {
            let mut alt = format!("【某小说网首发】\n{text}\n【完结感言】");
            if i % 2 == 0 {
                alt = alt.replacen("说道", "轻声说道", 30);
            }
            fs::write(corpus.join(format!("big-near-{i:02}.txt")), alt).unwrap();
            expected.insert((format!("big-{i:02}.txt"), format!("big-near-{i:02}.txt")));
        }
    }

    // 4) 50 cliche-heavy unrelated novels (must NOT falsely collide)
    for i in 0..45usize {
        let text = build_novel(90_000 + i, 220, true);
        fs::write(corpus.join(format!("cliche-med-{i:02}.txt")), &text).unwrap();
    }
    for i in 0..5usize {
        let text = build_novel(95_000 + i, 12_000, true);
        fs::write(corpus.join(format!("cliche-big-{i:02}.txt")), &text).unwrap();
    }

    let expected_groups = expected.len();
    println!(
        "Generated corpus in {:.2}s (expected groups: {expected_groups})",
        gen_start.elapsed().as_secs_f64()
    );

    let db = root.join("cache.sqlite");
    let opts = Options {
        roots: vec![corpus],
        mode: Mode::Similar,
        kinds: vec![Kind::Text],
        threshold: 85,
        disk: Disk::Ssd,
        workers: 0,
        ..Default::default()
    };

    for run_label in ["Cold scan", "Cached rescan"] {
        let t0 = Instant::now();
        let report = scan(&opts, &db, None, &Control::default()).unwrap();
        println!(
            "\n=== {run_label}: total {:.1} ms, groups={}, errors={}, cache_hits={} ===",
            t0.elapsed().as_secs_f64() * 1000.0,
            report.groups.len(),
            report.progress.errors,
            report.progress.cache_hits
        );
        for st in &report.stages {
            println!(
                "  stage={:?} input={} output={} elapsed={:.2}ms hits={} read_mb={:.2}",
                st.stage,
                st.input,
                st.output,
                st.elapsed_ms,
                st.hits,
                st.read_bytes as f64 / (1024.0 * 1024.0)
            );
        }
        assert_eq!(report.progress.errors, 0, "{:?}", report.issues);
        let mut actual = BTreeSet::new();
        for group in &report.groups {
            assert_eq!(group.files.len(), 2, "unexpected group {group:?}");
            let name = |i: usize| {
                std::path::Path::new(&group.files[i].path)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            };
            let mut names = [name(0), name(1)];
            names.sort();
            let [a, b] = names;
            assert!(actual.insert((a, b)));
        }
        assert_eq!(expected.difference(&actual).next(), None, "missing pair");
        assert_eq!(actual.difference(&expected).next(), None, "unexpected pair");
        println!("  Verified all {} pairs by filename", actual.len());
    }

    let db_size = fs::metadata(&db).map(|m| m.len()).unwrap_or(0);
    println!(
        "\nSQLite cache size: {:.2} MiB",
        db_size as f64 / (1024.0 * 1024.0)
    );
    let _ = fs::remove_dir_all(&root);
}
