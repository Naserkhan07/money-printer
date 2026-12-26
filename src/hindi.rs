//! Turns Hindi written in Devanagari into Roman letters ("namaste"), the way it is usually typed
//! in India. Everything else is left as it is.

const VIRAMA: char = '\u{94d}';
const NUKTA: char = '\u{93c}';

fn vowel(letter: char) -> Option<&'static str> {
    Some(match letter {
        'ऄ' | 'ऍ' | 'ऎ' | 'ए' => "e",
        'अ' => "a",
        'आ' => "aa",
        'इ' => "i",
        'ई' => "ee",
        'उ' => "u",
        'ऊ' => "oo",
        'ऋ' => "ri",
        'ऌ' => "li",
        'ऐ' => "ai",
        'ऑ' | 'ऒ' | 'ओ' => "o",
        'औ' => "au",
        _ => return None,
    })
}

/// The vowel signs written after a consonant.
fn sign(letter: char) -> Option<&'static str> {
    Some(match letter {
        '\u{93e}' => "aa",
        '\u{93f}' => "i",
        '\u{940}' => "ee",
        '\u{941}' => "u",
        '\u{942}' => "oo",
        '\u{943}' | '\u{944}' => "ri",
        '\u{945}'..='\u{947}' => "e",
        '\u{948}' => "ai",
        '\u{949}'..='\u{94b}' => "o",
        '\u{94c}' => "au",
        _ => return None,
    })
}

fn consonant(letter: char) -> Option<&'static str> {
    Some(match letter {
        'क' => "k",
        'ख' | '\u{959}' => "kh",
        'ग' => "g",
        'घ' | '\u{95a}' => "gh",
        'ङ' => "ng",
        'च' => "ch",
        'छ' => "chh",
        'ज' => "j",
        'झ' => "jh",
        'ञ' => "ny",
        'ट' | 'त' => "t",
        'ठ' | 'थ' => "th",
        'ड' | 'द' => "d",
        'ढ' | 'ध' => "dh",
        'ण' | 'न' => "n",
        '\u{929}' => "nn",
        'प' => "p",
        'फ' => "ph",
        'ब' => "b",
        'भ' => "bh",
        'म' => "m",
        'य' | '\u{95f}' => "y",
        'र' | '\u{95c}' => "r",
        '\u{931}' => "rr",
        'ल' | 'ळ' => "l",
        '\u{934}' => "ll",
        'व' => "v",
        'श' | 'ष' => "sh",
        'स' => "s",
        'ह' => "h",
        '\u{958}' => "q",
        '\u{95b}' => "z",
        '\u{95d}' => "rh",
        '\u{95e}' => "f",
        _ => return None,
    })
}

/// The sound of a consonant with a dot under it.
fn dotted(letter: char) -> Option<&'static str> {
    Some(match letter {
        'क' => "q",
        'ख' => "kh",
        'ग' => "gh",
        'ज' => "z",
        'ड' => "r",
        'ढ' => "rh",
        'फ' => "f",
        _ => return consonant(letter),
    })
}

fn ends_word(letter: Option<&char>) -> bool {
    letter.is_none_or(|letter| " \t\n\r.,!?;:\"'()[]{}<>-–—/\\|".contains(*letter))
}

pub fn to_roman(text: &str) -> String {
    if !text.chars().any(|letter| ('\u{900}'..='\u{97f}').contains(&letter)) {
        return text.to_string();
    }
    let letters: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut index = 0;
    while index < letters.len() {
        let letter = letters[index];
        index += 1;
        let sound = if letters.get(index) == Some(&NUKTA) {
            index += 1;
            dotted(letter)
        } else {
            consonant(letter)
        };
        if let Some(sound) = sound {
            out.push_str(sound);
            // A consonant carries an "a" unless something else follows or the word ends.
            match letters.get(index) {
                Some(&VIRAMA) => index += 1,
                Some(&next) if sign(next).is_some() => {
                    out.push_str(sign(next).unwrap_or_default());
                    index += 1;
                }
                next if ends_word(next) => {}
                _ => out.push('a'),
            }
        } else if let Some(sound) = vowel(letter).or_else(|| sign(letter)) {
            out.push_str(sound);
        } else {
            match letter {
                '\u{901}' | '\u{902}' => out.push('n'),
                '\u{903}' => out.push('h'),
                VIRAMA => {}
                '\u{964}' | '\u{965}' => out.push('.'),
                other => out.push(other),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pairs made with the Python version of this project.
    #[test]
    fn spelling_is_the_same_as_in_the_old_version() {
        let pairs: Vec<(String, String)> =
            serde_json::from_str(include_str!("../tests/data/hindi.json")).unwrap();
        assert!(pairs.len() > 5);
        for (hindi, roman) in pairs {
            assert_eq!(to_roman(&hindi), roman, "{hindi}");
        }
    }
}
