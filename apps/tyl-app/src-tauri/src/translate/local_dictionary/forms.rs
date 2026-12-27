//! Small, ordered fallback list for English MDX files without inflection links.
//! Never chain guesses: each candidate must resolve in the user's dictionary.
pub(super) fn base_forms(word: &str) -> Vec<String> {
    let word = word.to_ascii_lowercase();
    if let Some(stem) = word.strip_suffix("'s").or_else(|| word.strip_suffix("’s")) {
        return vec![stem.to_owned()];
    }
    if !word.bytes().all(|b| b.is_ascii_alphabetic()) {
        return vec![];
    }
    let base = match word.as_str() {
        "am" | "is" | "are" | "was" | "were" | "been" | "being" => "be",
        "did" | "does" | "done" | "doing" => "do",
        "had" | "has" => "have",
        "went" | "gone" | "going" => "go",
        "came" => "come",
        "ran" => "run",
        "sang" | "sung" | "singing" => "sing",
        "swam" | "swum" => "swim",
        "flew" | "flown" => "fly",
        "drove" | "driven" => "drive",
        "broke" | "broken" => "break",
        "chose" | "chosen" => "choose",
        "ate" | "eaten" => "eat",
        "got" | "gotten" => "get",
        "gave" | "given" => "give",
        "took" | "taken" => "take",
        "made" => "make",
        "saw" | "seen" => "see",
        "said" => "say",
        "knew" | "known" => "know",
        "thought" => "think",
        "bought" => "buy",
        "brought" => "bring",
        "wrote" | "written" => "write",
        "spoke" | "spoken" => "speak",
        "found" => "find",
        "left" => "leave",
        "felt" => "feel",
        "told" => "tell",
        "children" => "child",
        "men" => "man",
        "women" => "woman",
        "mice" => "mouse",
        "feet" => "foot",
        "teeth" => "tooth",
        "geese" => "goose",
        "better" | "best" => "good",
        "worse" | "worst" => "bad",
        "dying" => "die",
        "lying" => "lie",
        "tying" => "tie",
        _ => "",
    };
    if !base.is_empty() {
        return vec![base.into()];
    }
    if word.len() < 4 {
        return vec![];
    }
    if let Some(stem) = word.strip_suffix('s') {
        if ["ss", "us", "is"].iter().any(|s| word.ends_with(s)) || word == "news" {
            return vec![];
        }
        if let Some(root) = word.strip_suffix("ies") {
            if root.len() > 1 {
                return vec![format!("{root}y"), stem.into()];
            }
        }
        if let Some(root) = word.strip_suffix("ves") {
            return vec![stem.into(), format!("{root}f"), format!("{root}fe")];
        }
        if ["ses", "xes", "zes", "ches", "shes", "oes"]
            .iter()
            .any(|s| word.ends_with(s))
        {
            let root = &word[..word.len() - 2];
            return if matches!(root, "bus" | "gas") || root.ends_with("ss") {
                vec![root.into(), stem.into()]
            } else {
                vec![stem.into(), root.into()]
            };
        }
        return vec![stem.into()];
    }
    for ending in ["ing", "ed", "er", "est"] {
        let Some(stem) = word.strip_suffix(ending) else {
            continue;
        };
        if stem.len() < 2 || (matches!(ending, "er" | "est") && stem.len() < 3) {
            return vec![];
        }
        if let Some(root) = stem.strip_suffix('i') {
            if root.len() > 1 {
                return vec![format!("{root}y"), format!("{stem}e")];
            }
        }
        let last = stem.as_bytes()[stem.len() - 1];
        if stem.len() > 2
            && last == stem.as_bytes()[stem.len() - 2]
            && b"bdgklmnprstz".contains(&last)
        {
            return vec![stem.into(), stem[..stem.len() - 1].into()];
        }
        return vec![format!("{stem}e"), stem.into()];
    }
    vec![]
}
