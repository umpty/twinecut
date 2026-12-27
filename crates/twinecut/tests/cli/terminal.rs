//! What is asked when somebody sits at the terminal.
#![cfg(unix)]

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::common::Desk;
use crate::make::Zip;

/// Runs the program at a terminal of its own, which `script` makes, and answers its questions.
fn talk(desk: &Desk, arguments: &str, answers: &[(&str, &str)]) -> (i32, String) {
    let program = env!("CARGO_BIN_EXE_twinecut");
    let line = format!("{program} {arguments}");
    let mut command = Command::new("script");
    if cfg!(target_os = "macos") {
        command
            .args(["-q", "/dev/null", "/bin/sh", "-c"])
            .arg(format!("{line}; echo code $?"));
    } else {
        command
            .args(["-q", "-c"])
            .arg(format!("{line}; echo code $?"))
            .arg("/dev/null");
    }
    let mut child = command
        .current_dir(desk.path("."))
        .env_remove("TWINECUT_PASSWORD")
        .env("LC_ALL", "C")
        .env("SHELL", "/bin/sh")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the desk works");
    let mut input = child.stdin.take().expect("the desk works");
    let mut output = child.stdout.take().expect("the desk works");
    let mut said = String::new();
    let mut piece = [0; 1024];
    let mut left = answers.iter();
    let mut next = left.next();
    let mut heard = 0;
    loop {
        let length = output.read(&mut piece).expect("the desk works");
        if length == 0 {
            break;
        }
        said.push_str(&String::from_utf8_lossy(&piece[..length]));
        if let Some((question, answer)) = next
            && let Some(at) = said[heard..].find(question)
        {
            heard += at + question.len();
            // Nobody types before the question has been read, and only then the letters are hidden.
            std::thread::sleep(Duration::from_millis(300));
            writeln!(input, "{answer}").expect("the desk works");
            next = left.next();
        }
        if said.contains("code ") {
            // Without this `script` waits for more to be typed.
            break;
        }
    }
    drop(input);
    child.wait().expect("the desk works");
    assert_eq!(next, None, "{said}");
    let code = said
        .rsplit("code ")
        .next()
        .and_then(|code| code.trim().parse().ok());
    (code.expect("it ends with a code"), said)
}

#[test]
fn a_password_is_asked_until_it_is_right() {
    let desk = Desk::new();
    desk.real("aes256.zip");
    let question = "Password for aes256.zip: ";
    let answers = [(question, "not it"), (question, "secret")];
    let (code, said) = talk(&desk, "unpack aes256.zip", &answers);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("This password is wrong."), "{said}");
    assert!(!said.contains("secret"), "{said}");
    assert!(desk.path("tree/docs/a.txt").exists());
    // No answer is an answer.
    let (code, said) = talk(&desk, "list names.7z aes256.zip", &[]);
    assert_eq!(code, 1, "{said}");
    desk.real("names.7z");
    let (code, _) = talk(&desk, "test names.7z", &[("Password for names.7z: ", "")]);
    assert_eq!(code, 3);
}

#[test]
fn the_right_name_can_be_pointed_at() {
    let desk = Desk::new();
    desk.put("a.zip", &Zip::new().file(b"\xc4\xe3.txt", b"x").done());
    let (code, said) = talk(&desk, "unpack a.zip", &[("Number: ", "0")]);
    assert_eq!(code, 1, "{said}");
    assert_eq!(desk.names(), ["a.zip"]);
    let choice = said
        .lines()
        .find(|line| line.contains("你.txt"))
        .and_then(|line| line.split_whitespace().next())
        .unwrap_or_else(|| panic!("it is not one of the choices: {said}"))
        .to_owned();
    let (code, said) = talk(&desk, "unpack a.zip", &[("Number: ", &choice)]);
    assert_eq!(code, 0, "{said}");
    assert!(desk.path("你.txt").exists());
}
