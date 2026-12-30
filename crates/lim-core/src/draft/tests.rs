use super::*;

/// A draft of `md`, written in where the `|` is.
fn at(md: &str) -> Draft {
    let caret = md.find('|').unwrap();
    let mut d = Draft::new(1, &md.replacen('|', "", 1));
    d.settle_at(caret);
    d
}

/// The text with a `|` at the caret.
fn show(d: &Draft) -> String {
    let mut text = d.text().to_string();
    assert_eq!(
        d.region.as_ref().unwrap().start + d.selection().end,
        d.selection.end
    );
    text.insert(d.selection.end, '|');
    text
}

fn typing(d: &mut Draft, text: &str, now: u64) {
    let selection = d.selection();
    let mut value = d.value().to_string();
    value.replace_range(selection.clone(), text);
    let caret = selection.start + text.len();
    d.typed(&value, caret..caret, now);
}

fn enter(md: &str) -> String {
    let mut d = at(md);
    assert!(d.enter(), "{md:?}");
    show(&d)
}

#[test]
fn enter_starts_the_next_piece() {
    assert_eq!(enter("one| two"), "one\n\n|two");
    assert_eq!(enter("one|\n\ntwo"), "one\n\n|\n\ntwo");
    assert_eq!(enter("# T|\ntwo"), "# T\n\n|\n\ntwo");
    assert_eq!(enter("|one"), "|\n\none");
    assert_eq!(enter("- a|\n- b"), "- a\n- |\n- b");
    assert_eq!(enter("- a b| c"), "- a b\n- |c");
    assert_eq!(enter("- [x] a|"), "- [x] a\n- [ ] |");
    assert_eq!(enter("9. a|"), "9. a\n10. |");
    assert_eq!(enter("- a\n\n- b|"), "- a\n\n- b\n\n- |");
    assert_eq!(enter("- a|\n  - [ ] b"), "- a\n  - [ ] |\n  - [ ] b");
    assert_eq!(enter("- a\n  - b|"), "- a\n  - b\n  - |");
    assert_eq!(enter("> a |b"), "> a \n\n> |b");
    assert_eq!(enter("```rust|"), "```rust\n|\n```");
    assert_eq!(enter("```\na\n```|"), "```\na\n```\n\n|");
    let mut table = Draft::new(1, "| a |\n|--|\n");
    table.region = Some(0..11);
    table.select(11..11);
    assert!(table.enter());
    assert_eq!(table.text(), "| a |\n|--|\n\n");
}

#[test]
fn enter_on_an_empty_item_ends_the_list() {
    assert_eq!(enter("- a\n- |"), "- a\n\n|");
    assert_eq!(enter("- a\n- |\n- b"), "- a\n\n|\n\n- b");
    assert_eq!(enter("- a\n  - |"), "- a\n- |");
}

#[test]
fn enter_is_a_newline_in_code() {
    let mut d = at("```\na|\n```");
    assert!(!d.enter());
    assert_eq!(d.text(), "```\na\n```");
}

#[test]
fn backspace_at_the_start_joins() {
    let back = |md: &str| {
        let mut d = at(md);
        assert!(d.backspace(), "{md:?}");
        show(&d)
    };
    assert_eq!(back("one\n\n|two"), "one|two");
    assert_eq!(back("- a\n|- [ ] b\n- c"), "- a|b\n- c");
    assert_eq!(back("one\n\n|\n\ntwo"), "one|\n\ntwo");
    assert_eq!(back("```\nx\n```\n\n|two"), "```\nx\n```\n\n|two");
    assert_eq!(back("|one"), "|one");
    assert!(!at("one\n\nt|wo").backspace());
}

#[test]
fn tab_moves_an_item_with_what_is_in_it() {
    let tab = |md: &str, out| {
        let mut d = at(md);
        assert!(d.tab(out), "{md:?}");
        show(&d)
    };
    assert_eq!(
        tab("- a\n- b|\n  - c\n- d", false),
        "- a\n  - b|\n    - c\n- d"
    );
    assert_eq!(
        tab("- a\n  - b|\n    - c\n- d", true),
        "- a\n- b|\n  - c\n- d"
    );
    assert_eq!(tab("1. a\n2. b|", false), "1. a\n   2. b|");
    assert_eq!(tab("- a|", false), "- a|");
    assert_eq!(tab("- a|", true), "- a|");
    assert!(!at("```\na|\n```").tab(false));
}

#[test]
fn moving_on_drops_an_empty_piece() {
    let mut d = at("one|\n\ntwo\n");
    d.enter();
    assert!(d.step(true));
    assert_eq!(show(&d), "one\n\n|two\n");
    assert!(d.step(false));
    assert_eq!(show(&d), "one|\n\ntwo\n");
    assert!(!d.step(false));
    // Taken back as one.
    assert!(d.undo());
    assert_eq!(d.text(), "one\n\ntwo\n");
}

#[test]
fn a_word_is_undone_at_once() {
    let mut d = at("one|\n\ntwo");
    for (i, c) in ["a", "b", "c"].iter().enumerate() {
        typing(&mut d, c, 10 + i as u64);
    }
    typing(&mut d, "z", 9000);
    assert_eq!(show(&d), "oneabcz|\n\ntwo");
    d.undo();
    assert_eq!(show(&d), "oneabc|\n\ntwo");
    d.undo();
    assert_eq!(show(&d), "one|\n\ntwo");
    assert!(!d.undo());
    d.redo();
    d.redo();
    assert_eq!(show(&d), "oneabcz|\n\ntwo");
}

#[test]
fn a_pasted_list_is_split() {
    let mut d = at("|");
    typing(&mut d, "para\n\n- a\n- b", 1);
    assert_eq!(d.value(), "- b");
    assert_eq!(d.units().1, Some(2));
}

#[test]
fn an_open_fence_does_not_swallow_the_rest() {
    let mut d = at("|\n\nafter\n\n- x");
    typing(&mut d, "```", 1);
    let (units, i) = d.units();
    assert_eq!((units.len(), i), (3, Some(0)));
}

#[test]
fn someone_elses_edit_moves_the_caret_and_survives_undo() {
    let mut d = at("one\n\ntwo|\n\nthree");
    typing(&mut d, "!", 1);
    d.arrived(2, "zero\n\none\n\ntwo\n\nTHREE");
    assert_eq!(show(&d), "zero\n\none\n\ntwo!|\n\nTHREE");
    assert!(d.clashes().is_empty());
    d.undo();
    assert_eq!(show(&d), "zero\n\none\n\ntwo|\n\nTHREE");
    d.redo();
    assert_eq!(d.save(), Some((2, "zero\n\none\n\ntwo!\n\nTHREE".into())));
}

#[test]
fn the_same_place_keeps_mine_and_offers_theirs() {
    let mut d = at("one|\n\ntwo");
    typing(&mut d, "!", 1);
    d.arrived(2, "ONE\n\ntwo");
    assert_eq!(show(&d), "one!|\n\ntwo");
    assert_eq!(d.clashes()[0].theirs, "ONE");
    typing(&mut d, "?", 2);
    assert_eq!(&d.text()[d.clashes()[0].mine.clone()], "one!?");
    d.resolve(0, true);
    assert_eq!(show(&d), "ONE|\n\ntwo");
    d.undo();
    assert_eq!(d.text(), "one!?\n\ntwo");
}

#[test]
fn typing_goes_on_while_a_save_is_on_its_way() {
    let mut d = at("one|\n\ntwo");
    typing(&mut d, "a", 1);
    let (_, sent) = d.save().unwrap();
    typing(&mut d, "b", 2);
    assert_eq!(d.save(), None);
    // The server took it along with an agent's change.
    d.arrived(3, "onea\n\nTWO");
    assert_eq!(d.text(), "oneab\n\ntwo");
    d.saved(true);
    d.arrived(3, "onea\n\nTWO");
    assert_eq!(show(&d), "oneab|\n\nTWO");
    assert!(d.clashes().is_empty());
    assert_eq!(sent, "onea\n\ntwo");
    // One that failed is sent again on top of what is there.
    d.save().unwrap();
    d.saved(false);
    d.arrived(4, "onea\n\nTWO\n\nmore");
    assert_eq!(d.save(), Some((4, "oneab\n\nTWO\n\nmore".into())));
}

#[test]
fn a_save_whose_answer_was_lost_is_not_a_clash() {
    let mut d = at("one|");
    typing(&mut d, "a", 1);
    d.save().unwrap();
    typing(&mut d, "b", 2);
    d.saved(false);
    d.arrived(2, "onea");
    assert_eq!(d.save(), Some((2, "oneab".into())));
    assert!(d.clashes().is_empty());
}

/// Keys at random, with someone else adding lines: nothing breaks, their lines
/// stay, and undoing everything leaves the start plus their lines.
#[test]
fn random_keys() {
    let mut seed = 5_u64;
    let mut next = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let start = "# T\n\npara é\n\n- a\n- [ ] b\n  - c\n\n    more\n\n```\nx\n```\n\n| a |\n|--|\n| b |\n\nend\n";
    let words = [
        "x", "日本", "- ", "```", "\n", "# ", " ", "> ", "a\n\nb", "|",
    ];
    for round in 0..1500 {
        let mut d = Draft::new(1, start);
        d.begin(next(9), Caret::End);
        let mut server = start.to_string();
        let mut revision = 1;
        let others = round % 2 == 1;
        for turn in 0..30 {
            match next(if others { 13 } else { 11 }) {
                0..=3 => typing(&mut d, words[next(words.len())], turn * 400),
                4 | 5 if !d.enter() => typing(&mut d, "\n", turn * 400),
                6 => {
                    let caret = d.selection().end;
                    if !d.backspace() && caret > 0 {
                        let mut value = d.value().to_string();
                        let c = value[..caret].chars().next_back().unwrap().len_utf8();
                        value.replace_range(caret - c..caret, "");
                        d.typed(&value, caret - c..caret - c, turn * 400);
                    }
                }
                7 => drop(d.tab(next(2) == 0)),
                8 => drop(d.step(next(2) == 0)),
                9 => {
                    d.undo();
                }
                10 => d.moved(0..0),
                11 => {
                    if let Some((base, text)) = d.save() {
                        assert_eq!(base, revision);
                        revision += 1;
                        server = text;
                        d.saved(true);
                        d.arrived(revision, &server);
                    }
                }
                12 => {
                    let lines = server.matches('\n').count();
                    let line = next(lines + 1);
                    let mut all: Vec<&str> = server.split('\n').collect();
                    let theirs = format!("their{turn}");
                    all.insert(line, &theirs);
                    server = all.join("\n");
                    revision += 1;
                    d.arrived(revision, &server);
                    let offered = d.clashes().iter().any(|c| c.theirs.contains(&theirs));
                    assert!(d.text().contains(&theirs) || offered, "{round}");
                }
                _ => {}
            }
            let (units, at) = d.units();
            let region = d.region.clone().unwrap();
            assert!(units[at.unwrap()].range.end == region.end, "{round} {d:?}");
            assert!(
                region.start <= d.selection.start && d.selection.end <= region.end,
                "{round} {d:?}"
            );
            let _ = &d.text()[d.selection.clone()];
            for clash in d.clashes() {
                let _ = &d.text()[clash.mine.clone()];
            }
        }
        if !others {
            while d.redo() {}
            let last = d.text().to_string();
            loop {
                let (now, mut twice) = (d.text().to_string(), d.clone());
                if !d.undo() {
                    break;
                }
                twice.undo();
                twice.redo();
                assert_eq!(twice.text(), now, "{round} {:#?}", d.redo);
            }
            assert_eq!(d.text(), start, "{round}");
            while d.redo() {}
            assert_eq!(d.text(), last, "{round}");
        }
    }
}
