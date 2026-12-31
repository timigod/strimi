//! Track and catalogue identifiers share one normalization path.
fn lookup(table: &'static [(&str, &str)], key: &str) -> Option<&'static str> {
    table
        .binary_search_by_key(&key, |&(code, _)| code)
        .ok()
        .map(|i| table[i].1)
}

// Container tags use ISO codes, not the names and abbreviations in release feeds.
// Preserve explicit codes even when the language table has no two-letter form.
pub(super) fn language(code: &str) -> Option<String> {
    let base = code.split(['-', '_']).next()?.trim();
    if !matches!(base.len(), 2 | 3) || !base.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let base = base.to_ascii_lowercase();
    if matches!(base.as_str(), "und" | "zxx" | "mis" | "mul")
        || matches!(base.as_bytes(), [b'q', b'a'..=b't', _])
    {
        return None;
    }

    let iso = match base.as_str() {
        // Catalogue aliases and legacy identifiers outside the registry.
        "cn" => "zh",
        "fil" => "tl",
        "scc" => "sr",
        "scr" => "hr",
        "hbs" => "sh",
        "mol" => "ro",
        other => lookup(ISO, other).unwrap_or(other),
    };
    // Apply the registry after ISO conversion: retired bh now prefers bih.
    let preferred = lookup(PREFERRED, iso).unwrap_or(iso);
    Some(lookup(MEMBERS, preferred).unwrap_or(preferred).to_owned())
}

// ISO 639-2/T and 639-2/B to 639-1, sorted by three-letter identifier.
#[rustfmt::skip]
pub(super) const ISO: &[(&str, &str)] = &[
    ("aar", "aa"), ("abk", "ab"), ("afr", "af"), ("aka", "ak"), ("alb", "sq"),
    ("amh", "am"), ("ara", "ar"), ("arg", "an"), ("arm", "hy"), ("asm", "as"),
    ("ava", "av"), ("ave", "ae"), ("aym", "ay"), ("aze", "az"), ("bak", "ba"),
    ("bam", "bm"), ("baq", "eu"), ("bel", "be"), ("ben", "bn"), ("bih", "bh"),
    ("bis", "bi"), ("bod", "bo"), ("bos", "bs"), ("bre", "br"), ("bul", "bg"),
    ("bur", "my"), ("cat", "ca"), ("ces", "cs"), ("cha", "ch"), ("che", "ce"),
    ("chi", "zh"), ("chu", "cu"), ("chv", "cv"), ("cor", "kw"), ("cos", "co"),
    ("cre", "cr"), ("cym", "cy"), ("cze", "cs"), ("dan", "da"), ("deu", "de"),
    ("div", "dv"), ("dut", "nl"), ("dzo", "dz"), ("ell", "el"), ("eng", "en"),
    ("epo", "eo"), ("est", "et"), ("eus", "eu"), ("ewe", "ee"), ("fao", "fo"),
    ("fas", "fa"), ("fij", "fj"), ("fin", "fi"), ("fra", "fr"), ("fre", "fr"),
    ("fry", "fy"), ("ful", "ff"), ("geo", "ka"), ("ger", "de"), ("gla", "gd"),
    ("gle", "ga"), ("glg", "gl"), ("glv", "gv"), ("gre", "el"), ("grn", "gn"),
    ("guj", "gu"), ("hat", "ht"), ("hau", "ha"), ("heb", "he"), ("her", "hz"),
    ("hin", "hi"), ("hmo", "ho"), ("hrv", "hr"), ("hun", "hu"), ("hye", "hy"),
    ("ibo", "ig"), ("ice", "is"), ("ido", "io"), ("iii", "ii"), ("iku", "iu"),
    ("ile", "ie"), ("ina", "ia"), ("ind", "id"), ("ipk", "ik"), ("isl", "is"),
    ("ita", "it"), ("jav", "jv"), ("jpn", "ja"), ("kal", "kl"), ("kan", "kn"),
    ("kas", "ks"), ("kat", "ka"), ("kau", "kr"), ("kaz", "kk"), ("khm", "km"),
    ("kik", "ki"), ("kin", "rw"), ("kir", "ky"), ("kom", "kv"), ("kon", "kg"),
    ("kor", "ko"), ("kua", "kj"), ("kur", "ku"), ("lao", "lo"), ("lat", "la"),
    ("lav", "lv"), ("lim", "li"), ("lin", "ln"), ("lit", "lt"), ("ltz", "lb"),
    ("lub", "lu"), ("lug", "lg"), ("mac", "mk"), ("mah", "mh"), ("mal", "ml"),
    ("mao", "mi"), ("mar", "mr"), ("may", "ms"), ("mkd", "mk"), ("mlg", "mg"),
    ("mlt", "mt"), ("mon", "mn"), ("mri", "mi"), ("msa", "ms"), ("mya", "my"),
    ("nau", "na"), ("nav", "nv"), ("nbl", "nr"), ("nde", "nd"), ("ndo", "ng"),
    ("nep", "ne"), ("nld", "nl"), ("nno", "nn"), ("nob", "nb"), ("nor", "no"),
    ("nya", "ny"), ("oci", "oc"), ("oji", "oj"), ("ori", "or"), ("orm", "om"),
    ("oss", "os"), ("pan", "pa"), ("per", "fa"), ("pli", "pi"), ("pol", "pl"),
    ("por", "pt"), ("pus", "ps"), ("que", "qu"), ("roh", "rm"), ("ron", "ro"),
    ("rum", "ro"), ("run", "rn"), ("rus", "ru"), ("sag", "sg"), ("san", "sa"),
    ("sin", "si"), ("slk", "sk"), ("slo", "sk"), ("slv", "sl"), ("sme", "se"),
    ("smo", "sm"), ("sna", "sn"), ("snd", "sd"), ("som", "so"), ("sot", "st"),
    ("spa", "es"), ("sqi", "sq"), ("srd", "sc"), ("srp", "sr"), ("ssw", "ss"),
    ("sun", "su"), ("swa", "sw"), ("swe", "sv"), ("tah", "ty"), ("tam", "ta"),
    ("tat", "tt"), ("tel", "te"), ("tgk", "tg"), ("tgl", "tl"), ("tha", "th"),
    ("tib", "bo"), ("tir", "ti"), ("ton", "to"), ("tsn", "tn"), ("tso", "ts"),
    ("tuk", "tk"), ("tur", "tr"), ("twi", "tw"), ("uig", "ug"), ("ukr", "uk"),
    ("urd", "ur"), ("uzb", "uz"), ("ven", "ve"), ("vie", "vi"), ("vol", "vo"),
    ("wel", "cy"), ("wln", "wa"), ("wol", "wo"), ("xho", "xh"), ("yid", "yi"),
    ("yor", "yo"), ("zha", "za"), ("zho", "zh"), ("zul", "zu"),
];

// IANA Language Subtag Registry, 2026-12-29. Preferred-Value for retired
// language subtags, then Macrolanguage for all current members.
#[rustfmt::skip]
pub(super) const PREFERRED: &[(&str, &str)] = &[
    ("aam", "aas"), ("adp", "dz"), ("ajp", "apc"), ("ajt", "aeb"), ("asd", "snz"),
    ("aue", "ktz"), ("ayx", "nun"), ("bgm", "bcg"), ("bh", "bih"), ("bic", "bir"),
    ("bjd", "drl"), ("blg", "iba"), ("ccq", "rki"), ("cjr", "mom"), ("cka", "cmr"),
    ("cmk", "xch"), ("coy", "pij"), ("cqu", "quh"), ("dek", "sqm"), ("dit", "dif"),
    ("drh", "khk"), ("drr", "kzk"), ("drw", "prs"), ("gav", "dev"), ("gfx", "vaj"),
    ("ggn", "gvr"), ("gli", "kzk"), ("gti", "nyc"), ("guv", "duz"), ("hrr", "jal"),
    ("ibi", "opa"), ("ilw", "gal"), ("in", "id"), ("iw", "he"), ("jeg", "oyb"),
    ("ji", "yi"), ("jw", "jv"), ("kgc", "tdf"), ("kgh", "kml"), ("kgm", "plu"),
    ("koj", "kwv"), ("krm", "bmf"), ("ktr", "dtp"), ("kvs", "gdj"), ("kwq", "yam"),
    ("kxe", "tvd"), ("kxl", "kru"), ("kzj", "dtp"), ("kzt", "dtp"), ("lak", "ksp"),
    ("lii", "raq"), ("llo", "ngt"), ("lmm", "rmx"), ("meg", "cir"), ("mo", "ro"),
    ("mrd", "mgp"), ("mst", "mry"), ("mwj", "vaj"), ("myd", "aog"), ("myt", "mry"),
    ("nad", "xny"), ("ncp", "kdz"), ("nns", "nbr"), ("nnx", "ngv"), ("nom", "cbr"),
    ("nte", "eko"), ("nts", "pij"), ("nxu", "bpp"), ("oun", "vaj"), ("pat", "kxr"),
    ("pcr", "adx"), ("pmc", "huw"), ("pmk", "crr"), ("pmu", "phr"), ("ppa", "bfy"),
    ("ppr", "lcq"), ("prp", "gu"), ("pry", "prt"), ("puz", "pub"), ("sca", "hle"),
    ("shl", "mrh"), ("skk", "oyb"), ("smd", "kmb"), ("snb", "iba"), ("szd", "umi"),
    ("tdu", "dtp"), ("thc", "tpo"), ("thw", "ola"), ("thx", "oyb"), ("tie", "ras"),
    ("tkk", "twm"), ("tlw", "weo"), ("tmk", "tdg"), ("tmp", "tyj"), ("tne", "kak"),
    ("tnf", "prs"), ("tpw", "tpn"), ("tsf", "taj"), ("uok", "ema"), ("xba", "cax"),
    ("xia", "acn"), ("xkh", "waw"), ("xrq", "dmw"), ("xss", "zko"), ("ybd", "rki"),
    ("yma", "lrr"), ("ymt", "mtm"), ("yol", "enm"), ("yos", "zom"), ("yuu", "yug"),
    ("zir", "scv"), ("zkb", "kjh"),
];

#[rustfmt::skip]
pub(super) const MEMBERS: &[(&str, &str)] = &[
    ("aae", "sq"), ("aao", "ar"), ("aat", "sq"), ("abh", "ar"), ("abv", "ar"),
    ("acm", "ar"), ("acq", "ar"), ("acw", "ar"), ("acx", "ar"), ("acy", "ar"),
    ("adf", "ar"), ("aeb", "ar"), ("aec", "ar"), ("afb", "ar"), ("aii", "syr"),
    ("aju", "jrb"), ("aln", "sq"), ("als", "sq"), ("apc", "ar"), ("apd", "ar"),
    ("arb", "ar"), ("arq", "ar"), ("ars", "ar"), ("ary", "ar"), ("arz", "ar"),
    ("auz", "ar"), ("avl", "ar"), ("ayc", "ay"), ("ayh", "ar"), ("ayl", "ar"),
    ("ayn", "ar"), ("ayp", "ar"), ("ayr", "ay"), ("azb", "az"), ("azj", "az"),
    ("bcc", "bal"), ("bcl", "bik"), ("bdt", "gba"), ("bgn", "bal"), ("bgp", "bal"),
    ("bgq", "raj"), ("bhr", "mg"), ("bjn", "ms"), ("bln", "bik"), ("bmm", "mg"),
    ("bs", "sh"), ("btj", "ms"), ("bto", "bik"), ("bve", "ms"), ("bvu", "ms"),
    ("bxk", "luy"), ("bxm", "bua"), ("bxr", "bua"), ("bxu", "bua"), ("bzc", "mg"),
    ("cdo", "zh"), ("ciw", "oj"), ("cjy", "zh"), ("ckb", "ku"), ("cld", "syr"),
    ("cls", "sa"), ("cmn", "zh"), ("cnp", "zh"), ("cnr", "sh"), ("coa", "ms"),
    ("cpx", "zh"), ("cqd", "hmn"), ("crj", "cr"), ("crk", "cr"), ("crl", "cr"),
    ("crm", "cr"), ("csp", "zh"), ("csw", "cr"), ("cts", "bik"), ("cwd", "cr"),
    ("czh", "zh"), ("czo", "zh"), ("dgo", "doi"), ("dhd", "mwr"), ("dib", "din"),
    ("dik", "din"), ("dip", "din"), ("diq", "zza"), ("diw", "din"), ("dks", "din"),
    ("dty", "ne"), ("dup", "ms"), ("ebk", "bnc"), ("ekk", "et"), ("emk", "man"),
    ("enb", "kln"), ("esg", "gon"), ("esi", "ik"), ("esk", "ik"), ("eyo", "kln"),
    ("fat", "ak"), ("fbl", "bik"), ("ffm", "ff"), ("fub", "ff"), ("fuc", "ff"),
    ("fue", "ff"), ("fuf", "ff"), ("fuh", "ff"), ("fui", "ff"), ("fuq", "ff"),
    ("fuv", "ff"), ("gan", "zh"), ("gax", "om"), ("gaz", "om"), ("gbo", "grb"),
    ("gbp", "gba"), ("gbq", "gba"), ("gda", "raj"), ("gec", "grb"), ("gju", "raj"),
    ("gkp", "kpe"), ("gmm", "gba"), ("gno", "gon"), ("gnw", "gn"), ("gom", "kok"),
    ("grj", "grb"), ("grv", "grb"), ("gry", "grb"), ("gso", "gba"), ("gug", "gn"),
    ("gui", "gn"), ("gun", "gn"), ("gya", "gba"), ("hae", "om"), ("hak", "zh"),
    ("hax", "hai"), ("hdn", "hai"), ("hea", "hmn"), ("hji", "ms"), ("hma", "hmn"),
    ("hmc", "hmn"), ("hmd", "hmn"), ("hme", "hmn"), ("hmg", "hmn"), ("hmh", "hmn"),
    ("hmi", "hmn"), ("hmj", "hmn"), ("hml", "hmn"), ("hmm", "hmn"), ("hmp", "hmn"),
    ("hmq", "hmn"), ("hms", "hmn"), ("hmw", "hmn"), ("hmy", "hmn"), ("hmz", "hmn"),
    ("hnd", "lah"), ("hnj", "hmn"), ("hnm", "zh"), ("hno", "lah"), ("hoj", "raj"),
    ("hr", "sh"), ("hrm", "hmn"), ("hsn", "zh"), ("huj", "hmn"), ("id", "ms"),
    ("ida", "luy"), ("ike", "iu"), ("ikt", "iu"), ("jak", "ms"), ("jat", "lah"),
    ("jax", "ms"), ("jye", "jrb"), ("kby", "kr"), ("khk", "mn"), ("kiu", "zza"),
    ("kmr", "ku"), ("knc", "kr"), ("kng", "kg"), ("knn", "kok"), ("koi", "kv"),
    ("kpv", "kv"), ("krt", "kr"), ("kvb", "ms"), ("kvr", "ms"), ("kwy", "kg"),
    ("kxd", "ms"), ("lbk", "bnc"), ("lbl", "bik"), ("lce", "ms"), ("lcf", "ms"),
    ("ldi", "kg"), ("liw", "ms"), ("lkb", "luy"), ("lko", "luy"), ("lks", "luy"),
    ("lri", "luy"), ("lrm", "luy"), ("lsm", "luy"), ("ltg", "lv"), ("lto", "luy"),
    ("lts", "luy"), ("luh", "zh"), ("lvs", "lv"), ("lwg", "luy"), ("lzh", "zh"),
    ("max", "ms"), ("meo", "ms"), ("mfa", "ms"), ("mfb", "ms"), ("mhr", "chm"),
    ("min", "ms"), ("mku", "man"), ("mlq", "man"), ("mmr", "hmn"), ("mnk", "man"),
    ("mnp", "zh"), ("mqg", "ms"), ("mrj", "chm"), ("msc", "man"), ("msh", "mg"),
    ("msi", "ms"), ("mtr", "mwr"), ("mui", "ms"), ("mup", "raj"), ("muq", "hmn"),
    ("mve", "mwr"), ("mvf", "mn"), ("mwk", "man"), ("mww", "hmn"), ("nan", "zh"),
    ("nb", "no"), ("nhd", "gn"), ("niq", "kln"), ("nle", "luy"), ("nn", "no"),
    ("npi", "ne"), ("nyd", "luy"), ("obk", "bnc"), ("ojb", "oj"), ("ojc", "oj"),
    ("ojg", "oj"), ("ojs", "oj"), ("ojw", "oj"), ("oki", "kln"), ("orc", "om"),
    ("orn", "ms"), ("ors", "ms"), ("ory", "or"), ("otw", "oj"), ("pbt", "ps"),
    ("pbu", "ps"), ("pel", "ms"), ("pes", "fa"), ("pga", "ar"), ("phr", "lah"),
    ("pko", "kln"), ("plt", "mg"), ("pnb", "lah"), ("prs", "fa"), ("pse", "ms"),
    ("pst", "ps"), ("qub", "qu"), ("qud", "qu"), ("quf", "qu"), ("qug", "qu"),
    ("quh", "qu"), ("quk", "qu"), ("qul", "qu"), ("qup", "qu"), ("qur", "qu"),
    ("qus", "qu"), ("quw", "qu"), ("qux", "qu"), ("quy", "qu"), ("quz", "qu"),
    ("qva", "qu"), ("qvc", "qu"), ("qve", "qu"), ("qvh", "qu"), ("qvi", "qu"),
    ("qvj", "qu"), ("qvl", "qu"), ("qvm", "qu"), ("qvn", "qu"), ("qvo", "qu"),
    ("qvp", "qu"), ("qvs", "qu"), ("qvw", "qu"), ("qvz", "qu"), ("qwa", "qu"),
    ("qwc", "qu"), ("qwh", "qu"), ("qws", "qu"), ("qxa", "qu"), ("qxc", "qu"),
    ("qxh", "qu"), ("qxl", "qu"), ("qxn", "qu"), ("qxo", "qu"), ("qxp", "qu"),
    ("qxr", "qu"), ("qxt", "qu"), ("qxu", "qu"), ("qxw", "qu"), ("rag", "luy"),
    ("rbk", "bnc"), ("rbl", "bik"), ("rmc", "rom"), ("rmf", "rom"), ("rml", "rom"),
    ("rmn", "rom"), ("rmo", "rom"), ("rmw", "rom"), ("rmy", "rom"), ("rwr", "mwr"),
    ("scs", "den"), ("sdc", "sc"), ("sdh", "ku"), ("sdn", "sc"), ("sfm", "hmn"),
    ("sgc", "kln"), ("shu", "ar"), ("sjc", "zh"), ("skg", "mg"), ("skr", "lah"),
    ("spv", "or"), ("spy", "kln"), ("sr", "sh"), ("src", "sc"), ("sro", "sc"),
    ("ssh", "ar"), ("swc", "sw"), ("swh", "sw"), ("swv", "mwr"), ("taq", "tmh"),
    ("tdx", "mg"), ("tec", "kln"), ("thv", "tmh"), ("thz", "tmh"), ("tkg", "mg"),
    ("tmw", "ms"), ("ttq", "tmh"), ("tuy", "kln"), ("tw", "ak"), ("txy", "mg"),
    ("ubl", "bik"), ("umu", "del"), ("unm", "del"), ("urk", "ms"), ("uzn", "uz"),
    ("uzs", "uz"), ("vbk", "bnc"), ("vkk", "ms"), ("vkt", "ms"), ("vro", "et"),
    ("vsn", "sa"), ("wbr", "raj"), ("wry", "mwr"), ("wsg", "gon"), ("wuu", "zh"),
    ("xhe", "lah"), ("xmm", "ms"), ("xmv", "mg"), ("xmw", "mg"), ("xnr", "doi"),
    ("xpe", "kpe"), ("xsl", "den"), ("ydd", "yi"), ("yhd", "jrb"), ("yih", "yi"),
    ("yud", "jrb"), ("yue", "zh"), ("zaa", "zap"), ("zab", "zap"), ("zac", "zap"),
    ("zad", "zap"), ("zae", "zap"), ("zaf", "zap"), ("zai", "zap"), ("zam", "zap"),
    ("zao", "zap"), ("zaq", "zap"), ("zar", "zap"), ("zas", "zap"), ("zat", "zap"),
    ("zav", "zap"), ("zaw", "zap"), ("zax", "zap"), ("zca", "zap"), ("zcd", "zap"),
    ("zch", "za"), ("zeh", "za"), ("zgb", "za"), ("zgm", "za"), ("zgn", "za"),
    ("zhd", "za"), ("zhn", "za"), ("zlj", "za"), ("zlm", "ms"), ("zln", "za"),
    ("zlq", "za"), ("zmi", "ms"), ("zoo", "zap"), ("zpa", "zap"), ("zpb", "zap"),
    ("zpc", "zap"), ("zpd", "zap"), ("zpe", "zap"), ("zpf", "zap"), ("zpg", "zap"),
    ("zph", "zap"), ("zpi", "zap"), ("zpj", "zap"), ("zpk", "zap"), ("zpl", "zap"),
    ("zpm", "zap"), ("zpn", "zap"), ("zpo", "zap"), ("zpp", "zap"), ("zpq", "zap"),
    ("zpr", "zap"), ("zps", "zap"), ("zpt", "zap"), ("zpu", "zap"), ("zpv", "zap"),
    ("zpw", "zap"), ("zpx", "zap"), ("zpy", "zap"), ("zpz", "zap"), ("zqe", "za"),
    ("zsm", "ms"), ("zsr", "zap"), ("zte", "zap"), ("ztg", "zap"), ("ztl", "zap"),
    ("ztm", "zap"), ("ztn", "zap"), ("ztp", "zap"), ("ztq", "zap"), ("zts", "zap"),
    ("ztt", "zap"), ("ztu", "zap"), ("ztx", "zap"), ("zty", "zap"), ("zyb", "za"),
    ("zyg", "za"), ("zyj", "za"), ("zyn", "za"), ("zzj", "za"),
];

// QuickTime File Format, Language Codes. Variants differing only by
// region or script share a language. 95..127 are reserved.
pub(super) fn quicktime(id: u16) -> &'static str {
    #[rustfmt::skip]
    const CLASSIC: [&str; 95] = [
        "en", "fr", "de", "it", "nl", "sv", "es", "da", "pt", "no",
        "he", "ja", "ar", "fi", "el", "is", "mt", "tr", "hr", "zh",
        "ur", "hi", "th", "ko", "lt", "pl", "hu", "et", "lv", "se",
        "fo", "fa", "ru", "zh", "nl", "ga", "sq", "ro", "cs", "sk",
        "sl", "yi", "sr", "mk", "bg", "uk", "be", "uz", "kk", "az",
        "az", "hy", "ka", "ro", "ky", "tg", "tk", "mn", "mn", "ps",
        "ku", "ks", "sd", "bo", "ne", "sa", "mr", "bn", "as", "gu",
        "pa", "or", "ml", "kn", "ta", "te", "si", "my", "km", "lo",
        "vi", "id", "tl", "ms", "ms", "am", "ti", "om", "so", "sw",
        "rw", "rn", "ny", "mg", "eo",
    ];
    #[rustfmt::skip]
    const LATER: [&str; 24] = [
        "cy", "eu", "ca", "la", "qu", "gn", "ay", "tt", "ug", "dz",
        "jv", "su", "gl", "af", "br", "iu", "gd", "gv", "ga", "to",
        "el", "kl", "az", "nn",
    ];
    match id {
        0..=94 => CLASSIC[id as usize],
        128..=151 => LATER[id as usize - 128],
        _ => "und",
    }
}

// Windows primary language identifiers in AVI stream headers (MS-LCID).
pub(super) fn avi(id: u16) -> &'static str {
    #[rustfmt::skip]
    const PRIMARY: &[&str] = &[
        "und","ar","bg","ca","zh","cs","da","de","el","en","es","fi","fr","he","hu","is",
        "it","ja","ko","nl","no","pl","pt","rm","ro","ru","sh","sk","sq","sv","th","tr",
        "ur","id","uk","be","sl","et","lv","lt","tg","fa","vi","hy","az","eu","hsb","mk",
        "st","ts","tn","ve","xh","zu","af","ka","fo","hi","mt","se","ga","yi","ms","kk",
        "ky","sw","tk","uz","tt","bn","pa","gu","or","ta","te","kn","ml","as","mr","sa",
        "mn","bo","cy","km","lo","my","gl","kok","mni","sd","syr","si","chr","iu","am","tzm",
        "ks","ne","fy","ps","fil","dv","bin","ff","ha","ibb","yo","qu","nso","ba","lb","kl",
        "ig","kr","om","ti","gn","haw","la","so","ii","pap","arn","und","moh","und","br","und",
        "ug","mi","oc","co","gsw","sah","quc","rw","wo","und","und","und","prs","und","und","und",
        "und","gd","ku",
    ];
    match id {
        0x082e => "dsb",
        0x083c => "ga",
        0x103b | 0x143b => "smj",
        0x183b | 0x1c3b => "sma",
        0x203b => "sms",
        0x243b => "smn",
        _ => PRIMARY
            .get(usize::from(id & 0x3ff))
            .copied()
            .unwrap_or("und"),
    }
}
