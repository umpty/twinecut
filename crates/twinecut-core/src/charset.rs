//! Finds out in which character set an archive wrote its names, when it does not say so.
//!
//! Zip and the older formats store the bytes of whatever computer made them. Two sources help here:
//! `chardetng`, which knows how often letters follow each other in the languages of the web, and a
//! look at the character sets of DOS, which zip programs on Windows still use and the web never did.

use std::collections::BTreeSet;

use chardetng::{EncodingDetector, Iso2022JpDetection, Utf8Detection};
use encoding_rs::Encoding;

use crate::model::RawName;

/// The upper half of code page 850, which western Windows uses for the names in a zip.
const WESTERN: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜø£Ø×ƒáíóúñÑªº¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐└┴┬├─┼ãÃ╚╔╩╦╠═╬¤ðÐÊËÈıÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµþÞÚÛÙýÝ¯´\u{ad}±‗¾¶§÷¸°¨·¹³²■\u{a0}";
/// Code page 852, for central Europe.
const CENTRAL: &str = "ÇüéâäůćçłëŐőîŹÄĆÉĹĺôöĽľŚśÖÜŤťŁ×čáíóúĄąŽžĘę¬źČş«»░▒▓│┤ÁÂĚŞ╣║╗╝Żż┐└┴┬├─┼Ăă╚╔╩╦╠═╬¤đĐĎËďŇÍÎě┘┌█▄ŢŮ▀ÓßÔŃńňŠšŔÚŕŰýÝţ´\u{ad}˝˛ˇ˘§÷¸°¨˙űŘř■\u{a0}";
/// Code page 857, for Turkish.
const TURKISH: &str = "ÇüéâäàåçêëèïîıÄÅÉæÆôöòûùİÖÜø£ØŞşáíóúñÑĞğ¿®¬½¼¡«»░▒▓│┤ÁÂÀ©╣║╗╝¢¥┐└┴┬├─┼ãÃ╚╔╩╦╠═╬¤ºªÊËÈ■ÍÎÏ┘┌█▄¦Ì▀ÓßÔÒõÕµ■×ÚÛÙìÿ¯´\u{ad}±■¾¶§÷¸°¨·¹³²■\u{a0}";
/// Code page 775, for the Baltic languages.
const BALTIC: &str = "ĆüéāäģåćłēŖŗīŹÄÅÉæÆōöĢ¢ŚśÖÜø£Ø×¤ĀĪóŻżź”¦©®¬½¼Ł«»░▒▓│┤ĄČĘĖ╣║╗╝ĮŠ┐└┴┬├─┼ŲŪ╚╔╩╦╠═╬Žąčęėįšųūž┘┌█▄▌▐▀ÓßŌŃõÕµńĶķĻļņĒŅ’\u{ad}±“¾¶§÷„°∙·¹³²■\u{a0}";
/// Code page 737, for Greek.
const GREEK: &str = "ΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩαβγδεζηθικλμνξοπρσςτυφχψ░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀ωάέήϊίόύϋώΆΈΉΊΌΎΏ±≥≤ΪΫ÷≈°∙·√ⁿ²■\u{a0}";

/// A character set that an archive can have its names in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Charset {
    /// The name by which it is chosen, such as `shift_jis`.
    pub name: &'static str,
    /// Who uses it.
    pub label: &'static str,
    table: Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    Web(&'static Encoding),
    Dos(&'static str),
}

const fn web(name: &'static str, label: &'static str, encoding: &'static Encoding) -> Charset {
    Charset {
        name,
        label,
        table: Table::Web(encoding),
    }
}

const fn dos(name: &'static str, label: &'static str, letters: &'static str) -> Charset {
    Charset {
        name,
        label,
        table: Table::Dos(letters),
    }
}

/// Every character set that can be chosen.
pub const ALL: [Charset; 23] = [
    web("utf-8", "Unicode", encoding_rs::UTF_8),
    dos("cp850", "Western Europe, DOS", WESTERN),
    web("windows-1252", "Western Europe", encoding_rs::WINDOWS_1252),
    dos("cp852", "Central Europe, DOS", CENTRAL),
    web("windows-1250", "Central Europe", encoding_rs::WINDOWS_1250),
    web("shift_jis", "Japanese", encoding_rs::SHIFT_JIS),
    web("euc-jp", "Japanese, Unix", encoding_rs::EUC_JP),
    web("gb18030", "Chinese, simplified", encoding_rs::GB18030),
    web("big5", "Chinese, traditional", encoding_rs::BIG5),
    web("euc-kr", "Korean", encoding_rs::EUC_KR),
    web("cp866", "Cyrillic, DOS", encoding_rs::IBM866),
    web("windows-1251", "Cyrillic", encoding_rs::WINDOWS_1251),
    web("koi8-u", "Cyrillic, Unix", encoding_rs::KOI8_U),
    dos("cp737", "Greek, DOS", GREEK),
    web("windows-1253", "Greek", encoding_rs::WINDOWS_1253),
    dos("cp857", "Turkish, DOS", TURKISH),
    web("windows-1254", "Turkish", encoding_rs::WINDOWS_1254),
    web("windows-1255", "Hebrew", encoding_rs::WINDOWS_1255),
    web("windows-1256", "Arabic", encoding_rs::WINDOWS_1256),
    dos("cp775", "Baltic, DOS", BALTIC),
    web("windows-1257", "Baltic", encoding_rs::WINDOWS_1257),
    web("windows-1258", "Vietnamese", encoding_rs::WINDOWS_1258),
    web("windows-874", "Thai", encoding_rs::WINDOWS_874),
];

impl Charset {
    pub const UTF_8: Self = ALL[0];

    /// Finds a character set by its name, in capitals or not.
    pub fn named(name: &str) -> Option<Self> {
        ALL.into_iter()
            .find(|charset| charset.name.eq_ignore_ascii_case(name))
    }

    /// The text of the bytes. What is not in the character set becomes a replacement character.
    pub fn decode(self, bytes: &[u8]) -> String {
        match self.table {
            Table::Web(encoding) => encoding.decode_without_bom_handling(bytes).0.into_owned(),
            Table::Dos(letters) => {
                let letters: Vec<char> = letters.chars().collect();
                let letter = |byte: &u8| match byte.checked_sub(0x80) {
                    None => char::from(*byte),
                    Some(at) => letters
                        .get(usize::from(at))
                        .copied()
                        .unwrap_or(char::REPLACEMENT_CHARACTER),
                };
                bytes.iter().map(letter).collect()
            }
        }
    }

    fn fits(self, bytes: &[u8]) -> bool {
        !self.decode(bytes).contains(char::REPLACEMENT_CHARACTER)
    }
}

/// What the names look like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guess {
    /// From the most to the least likely. Never empty.
    pub candidates: Vec<Charset>,
    /// Whether the first one is good enough to go on without asking.
    pub clear: bool,
}

impl Guess {
    pub fn best(&self) -> Charset {
        self.candidates.first().copied().unwrap_or(Charset::UTF_8)
    }
}

/// Enough to be sure. More only takes time.
const MOST_BYTES: usize = 64 << 10;
/// Of the letters of a western name only some have an accent.
const DENSE: f64 = 0.5;
/// From here on the letters stand where they should.
const GOOD: f64 = 0.7;
/// By how many letters the first has to be better than the second.
const AHEAD: f64 = 1.4;
/// What the opinion of the detector of web pages counts, in letters.
const DETECTED: f64 = 1.0;
/// So many characters of Asia are enough for the statistics.
const ENOUGH: usize = 12;

/// Guesses the character set of names. `None` when none of them needs it.
pub fn guess<'a>(
    names: impl IntoIterator<Item = &'a RawName>,
    language: Option<&str>,
) -> Option<Guess> {
    let mut words = BTreeSet::new();
    let mut length = 0;
    for name in names {
        if name.unicode || str::from_utf8(&name.bytes).is_ok() {
            continue;
        }
        for part in name.bytes.split(|byte| *byte == b'/') {
            if str::from_utf8(part).is_err() && length < MOST_BYTES && words.insert(part) {
                length += part.len();
            }
        }
    }
    if words.is_empty() {
        return None;
    }
    let sample: Vec<u8> = words.into_iter().collect::<Vec<_>>().join(&b"\n"[..]);
    Some(judge(&sample, language))
}

fn judge(sample: &[u8], language: Option<&str>) -> Guess {
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(sample, true);
    let detected = named(detector.guess(None, Utf8Detection::Deny));
    let mut ranked: Vec<Score> = ALL
        .into_iter()
        .filter_map(|charset| Score::of(charset, sample, language))
        .collect();
    for score in &mut ranked {
        if Some(score.charset) == detected && score.average > GOOD {
            score.points += DETECTED;
        }
    }
    ranked.sort_by(|one, other| other.points.total_cmp(&one.points));
    // On a computer of the country its own letters go before those of Asia.
    let is_native = |charset: Charset| {
        let country = language.and_then(country);
        country.is_some_and(|country| charset.is_used_in(country))
    };
    let native = ranked
        .first()
        .is_some_and(|first| is_native(first.charset) && first.average > 0.9);
    let asian = asian(&detector, sample, language).filter(|_| !native);

    let mut candidates: Vec<Charset> = Vec::new();
    let clear = match (ranked.first(), asian) {
        // The accents of a western name are few. That of Asia hardly has a letter without one.
        (first, Some((charset, clear)))
            if first.is_none_or(|first| !first.is_latin || first.average < GOOD) =>
        {
            candidates.push(charset);
            candidates.extend(ranked.iter().map(|score| score.charset));
            clear && first.is_none_or(|first| first.average < 0.95)
        }
        (Some(first), asian) => {
            let ahead = ranked[1..]
                .iter()
                .find(|other| !same(sample, first.charset, other.charset))
                .is_none_or(|second| first.points - second.points > AHEAD);
            candidates.extend(ranked.iter().map(|score| score.charset));
            candidates.splice(1..1, asian.map(|(charset, _)| charset));
            ahead && first.average > GOOD && (asian.is_none() || first.count > 2.0)
        }
        _ => false,
    };
    // Somebody who is asked has to find the characters of Asia among the first answers.
    let others = ALL
        .into_iter()
        .filter(|charset| charset.is_asian() && charset.fits(sample));
    let place = candidates.len().min(2);
    candidates.splice(place..place, others);
    candidates.extend(ALL.into_iter().filter(|charset| charset.fits(sample)));
    let mut seen = Vec::new();
    candidates.retain(|charset| {
        let new = !seen.contains(&charset.name);
        seen.push(charset.name);
        new
    });
    if candidates.is_empty() {
        candidates.push(Charset::UTF_8);
    }
    // Vietnamese puts its accents in bytes of their own, and what it looks like then is anyone's guess.
    let clear = clear && candidates[0].name != "windows-1258";
    Guess { candidates, clear }
}

/// The best character set of Asia, where one character takes two bytes, and whether it is certain.
fn asian(
    detector: &EncodingDetector,
    sample: &[u8],
    language: Option<&str>,
) -> Option<(Charset, bool)> {
    let guess = |country: Option<&str>| {
        let encoding = detector.guess(country.map(str::as_bytes), Utf8Detection::Deny);
        named(encoding).filter(|charset| charset.is_asian() && charset.fits(sample))
    };
    let plain = guess(None);
    let local = language
        .and_then(country)
        .and_then(|country| guess(Some(country)));
    let charset = plain.or(local)?;
    let text = charset.decode(sample);
    let count = text.chars().filter(|letter| !letter.is_ascii()).count();
    let kana = text
        .chars()
        .filter(|letter| matches!(letter, '\u{3041}'..='\u{30ff}'))
        .count();
    let clear = plain.is_some() && (count >= ENOUGH || local == plain || kana * 3 >= count);
    Some((charset, clear))
}

fn same(sample: &[u8], one: Charset, other: Charset) -> bool {
    one.decode(sample) == other.decode(sample)
}

fn named(encoding: &'static Encoding) -> Option<Charset> {
    let encoding = match encoding.name() {
        "GBK" => encoding_rs::GB18030,
        "ISO-8859-2" => encoding_rs::WINDOWS_1250,
        "ISO-8859-5" => encoding_rs::WINDOWS_1251,
        "ISO-8859-6" => encoding_rs::WINDOWS_1256,
        "ISO-8859-7" => encoding_rs::WINDOWS_1253,
        "ISO-8859-8" => encoding_rs::WINDOWS_1255,
        _ => encoding,
    };
    ALL.into_iter()
        .find(|charset| charset.table == Table::Web(encoding))
}

fn country(language: &str) -> Option<&'static str> {
    let language = language.to_ascii_lowercase().replace('_', "-");
    Some(match language.split(['-', '.']).next()? {
        "ja" => "jp",
        "ko" => "kr",
        "zh" if ["tw", "hk", "mo", "hant"]
            .iter()
            .any(|part| language.contains(part)) =>
        {
            "tw"
        }
        "zh" => "cn",
        "ru" => "ru",
        "uk" => "ua",
        "be" => "by",
        "bg" => "bg",
        "sr" => "rs",
        "el" => "gr",
        "tr" => "tr",
        "he" => "il",
        "ar" => "ae",
        "th" => "th",
        "vi" => "vn",
        "pl" => "pl",
        "cs" => "cz",
        "hu" => "hu",
        "ro" | "sk" | "sl" | "hr" => "ro",
        "lv" | "lt" | "et" => "lv",
        "en" | "de" | "fr" | "es" | "pt" | "it" | "nl" | "da" | "sv" | "nb" | "no" | "fi" => "west",
        _ => return None,
    })
}

/// How well the letters of a sample stand where a language would put them.
struct Score {
    charset: Charset,
    /// One for every letter in a good place, less for the others.
    points: f64,
    count: f64,
    average: f64,
    is_latin: bool,
}

/// The letters of a character set by how often its languages use them.
fn letters(charset: Charset) -> Option<[&'static str; 2]> {
    Some(match charset.name {
        "cp850" | "windows-1252" => ["éèêëàáâäåçìíîïñòóöôúùûüßæø", "ãõýœðþ"],
        "cp852" | "windows-1250" => ["áąăćčęéěíîłńóöőřśşšţůúüűýžźż", "äâďçëĺľňôŕťđß"],
        "cp857" | "windows-1254" => ["çğıiöşü", "âîûéáà"],
        "cp775" | "windows-1257" => ["āąčēęėģīįķļņšųūž", "éóöõüäåøæłńśźż"],
        "cp866" | "windows-1251" | "koi8-u" => {
            ["абвгдежзийклмнопрстуфхцчшщъыьэюя", "ёєіїґўђјљњћџѓќѕ"]
        }
        "cp737" | "windows-1253" => ["αβγδεζηθικλμνξοπρσςτυφχψωάέήίόύώ", "ϊϋΐΰ"],
        "windows-1255" => ["אבגדהוזחטיךכלםמןנסעףפץצקרשת", ""],
        "windows-1256" => ["ابتثجحخدذرزسشصضطظعغفقكلمنهوىيةءأإآؤئ", "پچژگ"],
        "windows-874" => ["กขคฆงจฉชซฌญฎฏฐฑฒณดตถทธนบปผฝพฟภมยรลวศษสหฬอฮะัาำิีึืุูเแโใไ็่้๊๋์ๆฯ", ""],
        "windows-1258" => [
            "ăâđêôơưáàéèíóúù\u{300}\u{301}\u{303}\u{309}\u{323}",
            "ßäëïöü",
        ],
        _ => return None,
    })
}

const HARMLESS: &str = "’‘“”„–—°ªº€£§«»¿¡…•¤";

impl Score {
    /// `None` when there is nothing to say about this character set.
    fn of(charset: Charset, sample: &[u8], language: Option<&str>) -> Option<Self> {
        let [often, seldom] = letters(charset)?;
        let text: Vec<char> = charset.decode(sample).chars().collect();
        let is_latin = often.contains(|letter: char| u32::from(letter) < 0x250);
        let (mut points, mut count, mut plain) = (0.0, 0.0, 0.0);
        for (at, letter) in text.iter().enumerate() {
            if letter.is_ascii() {
                plain += f64::from(u8::from(letter.is_ascii_alphabetic()));
                continue;
            }
            count += 1.0;
            let before = at.checked_sub(1).map(|at| text[at]);
            let after = text.get(at + 1);
            let small = letter.to_lowercase().next().unwrap_or(*letter);
            let misplaced = letter.is_uppercase() && before.is_some_and(char::is_lowercase)
                || letter.is_lowercase() && after.is_some_and(|after| after.is_uppercase());
            // No language mixes the letters of two scripts within a word.
            let mixed = !is_latin
                && [before.as_ref(), after]
                    .into_iter()
                    .flatten()
                    .any(char::is_ascii_alphabetic);
            // In Portuguese this one comes in front of two letters, in Romanian it means another set.
            let portuguese =
                charset.is_western() && small == 'ã' && matches!(after, Some('o' | 'e'));
            // Two dots on these say that a vowel next to it is spoken by itself.
            let lonely = charset.is_western()
                && matches!(small, 'ë' | 'ï')
                && ![before.as_ref(), after]
                    .into_iter()
                    .flatten()
                    .any(|letter| "aeiouyéAEIOUY".contains(*letter));
            points += if HARMLESS.contains(*letter) {
                0.2
            } else if lonely {
                0.0
            } else if !small.is_alphabetic() && !often.contains(small) || misplaced || mixed {
                -1.0
            } else if often.contains(small) || portuguese {
                1.0
            } else if seldom.contains(small) {
                0.5
            } else {
                -0.3
            };
        }
        if count == 0.0 {
            return None;
        }
        if is_latin && count / (count + plain) > DENSE {
            // Only a word like "été" is like this, never many of them.
            points -= count * 0.5;
        }
        let average = points / count;
        // Between equals the language of the user decides, and then how many people use it.
        let native = language
            .and_then(country)
            .is_some_and(|country| charset.is_used_in(country));
        points += match charset.name {
            _ if native => 1.5,
            "cp857" | "windows-1254" | "windows-1258" => -0.7,
            "cp775" | "windows-1257" => -1.0,
            _ => 0.0,
        };
        Some(Self {
            charset,
            points,
            count,
            average,
            is_latin,
        })
    }
}

impl Charset {
    fn is_western(self) -> bool {
        matches!(self.name, "cp850" | "windows-1252")
    }

    fn is_asian(self) -> bool {
        matches!(
            self.name,
            "shift_jis" | "euc-jp" | "gb18030" | "big5" | "euc-kr"
        )
    }

    fn is_used_in(self, country: &str) -> bool {
        match self.name {
            "cp866" | "windows-1251" => matches!(country, "ru" | "ua" | "by" | "bg" | "rs"),
            "cp852" | "windows-1250" => matches!(country, "pl" | "cz" | "hu" | "ro"),
            "cp850" | "windows-1252" => country == "west",
            "cp857" | "windows-1254" => country == "tr",
            "cp775" | "windows-1257" => country == "lv",
            "cp737" | "windows-1253" => country == "gr",
            "windows-1255" => country == "il",
            "windows-1256" => country == "ae",
            "windows-874" => country == "th",
            _ => false,
        }
    }
}
