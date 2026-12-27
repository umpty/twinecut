//! Names as people write them, in the character sets that their computers used.

use std::collections::HashMap;

use twinecut_core::charset::{Charset, Guess, guess};
use twinecut_core::model::RawName;

/// A language, the character sets it was written in, and names in it.
const NAMES: [(&str, &[&str], &str); 19] = [
    (
        "ja",
        &["shift_jis", "euc-jp"],
        "新しいフォルダー/家族の写真.jpg/会議の議事録.txt",
    ),
    (
        "zh_CN",
        &["gb18030"],
        "新建文件夹/我的照片.jpg/会议记录和工作计划.txt",
    ),
    (
        "zh-TW",
        &["big5"],
        "新增資料夾/我的照片.jpg/會議記錄與工作計畫.txt",
    ),
    (
        "ko",
        &["euc-kr"],
        "새 폴더/가족 사진.jpg/회의 기록 문서.txt",
    ),
    (
        "ru",
        &["cp866", "windows-1251", "koi8-u"],
        "Новая папка/Фотографии с дачи.jpg/Договор аренды.txt",
    ),
    (
        "uk",
        &["windows-1251"],
        "Нова папка/Фотографії з відпустки.jpg/Договір оренди.txt",
    ),
    (
        "bg",
        &["cp866", "windows-1251"],
        "Нова папка/Снимки от почивката.jpg/Договор за наем.txt",
    ),
    (
        "el",
        &["cp737", "windows-1253"],
        "Νέος φάκελος/Φωτογραφίες διακοπών.jpg/Συμβόλαιο.txt",
    ),
    (
        "tr",
        &["cp857", "windows-1254"],
        "Yeni klasör/Tatil fotoğrafları.jpg/Sözleşme taslağı.txt",
    ),
    (
        "he",
        &["windows-1255"],
        "תיקייה חדשה/תמונות מהחופשה.jpg/חוזה שכירות.txt",
    ),
    (
        "ar",
        &["windows-1256"],
        "مجلد جديد/صور العطلة.jpg/عقد الإيجار.txt",
    ),
    (
        "th",
        &["windows-874"],
        "โฟลเดอร์ใหม่/รูปถ่ายครอบครัว.jpg/สัญญาเช่า.txt",
    ),
    (
        "pl",
        &["cp852", "windows-1250"],
        "Zdjęcia z wakacji/Umowa najmu, część druga.txt/Żółta łódź.jpg",
    ),
    (
        "cs",
        &["cp852", "windows-1250"],
        "Nová složka/Fotky z dovolené, léto.jpg/Příloha ke smlouvě.txt",
    ),
    (
        "hu",
        &["cp852", "windows-1250"],
        "Új mappa/Családi fényképek.jpg/Bérleti szerződés.txt",
    ),
    (
        "lt",
        &["cp775", "windows-1257"],
        "Naujas aplankas/Atostogų nuotraukos, šeima.jpg/Sutartis dėl žemės.txt",
    ),
    (
        "de",
        &["cp850", "windows-1252"],
        "Verträge/Fotos von Jürgen.jpg/Größe und Maße.txt/Übersicht.txt",
    ),
    (
        "fr",
        &["cp850", "windows-1252"],
        "Vidéos/Été à la plage.jpg/Reçu du garçon.txt/Mémoire de thèse.txt",
    ),
    (
        "es",
        &["cp850", "windows-1252"],
        "Año nuevo/Canción de cuna.mp3/Montaña.jpg/Información.txt",
    ),
];

/// The bytes that a character set has for a text.
fn encode(charset: Charset, text: &str) -> Vec<u8> {
    let single: HashMap<char, u8> = (0..=u8::MAX)
        .rev()
        .filter_map(|byte| Some((charset.decode(&[byte]).chars().next()?, byte)))
        .collect();
    let known: Option<Vec<u8>> = text
        .chars()
        .map(|letter| single.get(&letter).copied())
        .collect();
    known.unwrap_or_else(|| {
        let encoding = encoding_rs::Encoding::for_label(charset.name.as_bytes());
        let (bytes, _, missing) = encoding.expect("only DOS has others").encode(text);
        assert!(!missing, "{} cannot write {text}", charset.name);
        bytes.into_owned()
    })
}

fn guess_of(text: &str, charset: &str, language: Option<&str>) -> (Guess, Vec<u8>) {
    let charset = Charset::named(charset).expect("it is one of ours");
    let bytes = encode(charset, text);
    let name = RawName::unknown(bytes.as_slice());
    (guess([&name], language).expect("it is not UTF-8"), bytes)
}

#[test]
fn names_come_out_right_on_a_computer_in_their_language() {
    for (language, charsets, text) in NAMES {
        for charset in charsets {
            let (guess, bytes) = guess_of(text, charset, Some(language));
            assert_eq!(guess.best().decode(&bytes), text, "{language} {charset}");
            assert!(guess.clear, "{language} {charset}");
        }
    }
}

/// Without a language, what is wrong has to be asked, and the right one has to be among the answers.
#[test]
fn elsewhere_nothing_is_wrong_without_a_question() {
    let mut asked = 0;
    let mut all = 0;
    for (language, charsets, text) in NAMES {
        for charset in charsets {
            for user in [None, Some("en-US"), Some("xx")] {
                let (guess, bytes) = guess_of(text, charset, user);
                let right = guess.best().decode(&bytes) == text;
                assert!(right || !guess.clear, "{language} {charset} {user:?}");
                let offered = |charset: &Charset| charset.decode(&bytes) == text;
                assert!(
                    guess.candidates.iter().take(6).any(offered),
                    "{language} {charset}"
                );
                asked += usize::from(!guess.clear);
                all += 1;
            }
        }
    }
    assert!(asked * 4 < all, "{asked} questions for {all} archives");
}

#[test]
fn what_is_unicode_needs_no_guess() {
    let names = [RawName::unicode("é"), RawName::unknown("plain, é")];
    assert_eq!(guess(&names, None), None);
    assert_eq!(guess(&[], None), None);
}
