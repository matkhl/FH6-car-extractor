//! Readable names for car archive stems such as `POR_911GT3RS_23`.

const MAKERS: &[(&str, &str)] = &[
    ("343", "343 Industries"),
    ("AC", "AC"),
    ("ACU", "Acura"),
    ("AH", "Austin-Healey"),
    ("ALF", "Alfa Romeo"),
    ("APO", "Apollo"),
    ("ARI", "Ariel"),
    ("AST", "Aston Martin"),
    ("AUD", "Audi"),
    ("BAC", "BAC"),
    ("BEN", "Bentley"),
    ("BMW", "BMW"),
    ("BUI", "Buick"),
    ("CAD", "Cadillac"),
    ("CAN", "Can-Am"),
    ("CHE", "Chevrolet"),
    ("CHR", "Chrysler"),
    ("CIT", "Citroën"),
    ("DAT", "Datsun"),
    ("DEL", "DeLorean"),
    ("DOD", "Dodge"),
    ("EXO", "Exomotive"),
    ("FER", "Ferrari"),
    ("FIA", "Fiat"),
    ("FOR", "Ford"),
    ("GMA", "Gordon Murray"),
    ("GMC", "GMC"),
    ("HEN", "Hennessey"),
    ("HOL", "Holden"),
    ("HON", "Honda"),
    ("HYU", "Hyundai"),
    ("JAG", "Jaguar"),
    ("JEE", "Jeep"),
    ("KOE", "Koenigsegg"),
    ("KTM", "KTM"),
    ("LAM", "Lamborghini"),
    ("LAN", "Lancia"),
    ("LEX", "Lexus"),
    ("LIN", "Lincoln"),
    ("LOT", "Lotus"),
    ("LR", "Land Rover"),
    ("LUC", "Lucid"),
    ("MAS", "Maserati"),
    ("MAZ", "Mazda"),
    ("MCL", "McLaren"),
    ("MER", "Mercedes-Benz"),
    ("MEY", "Meyers"),
    ("MG", "MG"),
    ("MIN", "Mini"),
    ("MIT", "Mitsubishi"),
    ("NIS", "Nissan"),
    ("OPE", "Opel"),
    ("PAG", "Pagani"),
    ("PEU", "Peugeot"),
    ("PLY", "Plymouth"),
    ("POL", "Polestar"),
    ("PON", "Pontiac"),
    ("POR", "Porsche"),
    ("RAM", "Ram"),
    ("REN", "Renault"),
    ("RIM", "Rimac"),
    ("RIV", "Rivian"),
    ("SAL", "Saleen"),
    ("SHE", "Shelby"),
    ("SUB", "Subaru"),
    ("TOY", "Toyota"),
    ("TVR", "TVR"),
    ("VAU", "Vauxhall"),
    ("VOL", "Volvo"),
    ("VW", "Volkswagen"),
    ("ZEN", "Zenvo"),
];

/// The maker for a stem's prefix, or the prefix itself when unknown.
pub fn maker(stem: &str) -> String {
    let code = stem.split('_').next().unwrap_or(stem).to_ascii_uppercase();
    MAKERS
        .iter()
        .find(|(c, _)| *c == code)
        .map_or(code, |(_, name)| (*name).to_owned())
}

/// Insert spaces at case changes: `NSXTypeS` → `NSX Type S`.
fn spaced(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 && c.is_uppercase() {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if prev.is_lowercase() || (prev.is_uppercase() && next_lower) {
                out.push(' ');
            }
        }
        out.push(c);
    }
    out
}

/// `POR_911GT3RS_23` → `2023 Porsche 911GT3RS`; unknown shapes stay as they are.
pub fn display(stem: &str) -> String {
    let parts: Vec<&str> = stem.split('_').collect();
    if parts.len() < 3 {
        return stem.to_owned();
    }
    let year = parts[parts.len() - 1];
    let model = parts[1..parts.len() - 1].iter().map(|p| spaced(p)).collect::<Vec<_>>().join(" ");
    let year = match year.parse::<u32>() {
        Ok(y) if year.len() == 2 => Some(if y <= 40 { 2000 + y } else { 1900 + y }),
        _ => None,
    };
    match year {
        Some(y) => format!("{y} {} {model}", maker(stem)),
        None => format!("{} {model}", maker(stem)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_names() {
        assert_eq!(display("POR_911GT3RS_23"), "2023 Porsche 911GT3RS");
        assert_eq!(display("ACU_NSXTypeS_22"), "2022 Acura NSX Type S");
        assert_eq!(display("ALF_155_92"), "1992 Alfa Romeo 155");
        assert_eq!(display("AnimResourceConfig"), "AnimResourceConfig");
        assert_eq!(maker("por_911_19"), "Porsche");
    }
}
