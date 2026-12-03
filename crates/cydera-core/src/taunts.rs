//! Phrases pré-enregistrées quand quelqu'un te dépasse au classement. `{nom}` = celui qui t'a dépassé,
//! `{periode}` = « aujourd'hui », « cette semaine », « ce mois-ci » ou « ce semestre » (jointes par « et »).

pub const PHRASES: [&str; 32] = [
    "{nom} t'a dépassé {periode}. Bouge-toi et redépasse-le !",
    "Aïe : {nom} vient de passer devant toi {periode}. Tu vas laisser faire ?",
    "{nom} bosse pendant que tu traînes : il te double {periode}.",
    "Alerte dépassement ! {nom} est devant toi {periode}. À toi de jouer.",
    "{nom} t'a pris la place {periode}. Un chrono, vite, et on le rattrape.",
    "Pendant que tu lisais ça, {nom} te dépassait {periode}. Lance le chrono.",
    "{nom} est passé devant toi {periode}. Ta revanche commence maintenant.",
    "Doublé par {nom} {periode} ! Ça se rattrape avec une bonne session.",
    "{nom} te devance {periode}. Un petit effort et tu repasses devant.",
    "Eh, {nom} t'a dépassé {periode}. Il va falloir sortir les révisions.",
    "{nom} vient de te griller {periode}. On ne se laisse pas faire !",
    "Tu perds une place : {nom} te passe devant {periode}. Réagis.",
    "{nom} a mis les gaz {periode} et te dépasse. Et toi ?",
    "Ouille, {nom} t'a doublé {periode}. Une heure de travail et c'est réglé.",
    "{nom} grimpe devant toi {periode}. Ne le laisse pas s'installer.",
    "Message urgent : {nom} est devant toi {periode}. Dépasse-le, vite.",
    "{nom} t'a dépassé {periode} : l'occasion parfaite de t'y remettre.",
    "{nom} prend les devants {periode}. Montre-lui qui bosse le plus.",
    "Classement : {nom} passe devant toi {periode}. Pas de panique, mais bouge.",
    "Tu n'as plus la place : {nom} te dépasse {periode}. Reprends-la.",
    "{nom} te double {periode}. Ton chrono t'attend.",
    "Bravo à {nom} qui te dépasse {periode}… à toi de lui répondre.",
    "{nom} est monté devant toi {periode}. Une session de plus et c'est à toi.",
    "Dépassé par {nom} {periode} ! Il est temps de réviser.",
    "{nom} te passe devant {periode}. Ce n'est pas fini : relance le chrono.",
    "Petit rappel amical : {nom} te dépasse {periode}. Allez, au boulot.",
    "{nom} vient de prendre l'avantage {periode}. Reprends-le !",
    "{nom} t'a doublé {periode}. Le classement ne va pas se remonter tout seul.",
    "Plus un mot : {nom} est devant toi {periode}. Dépasse-le.",
    "{nom} te devance {periode}. Courage, quelques minutes suffisent peut-être.",
    "Surprise : {nom} t'a dépassé {periode}. Réponds en révisant.",
    "{nom} passe devant toi {periode}. C'est à ton tour de le chasser.",
];

/// Choisit une phrase au hasard (`seed`), différente de `derniere` quand c'est possible, et la remplit.
/// Renvoie le texte et l'indice choisi.
pub fn pick(seed: u64, derniere: Option<usize>, nom: &str, periode: &str) -> (String, usize) {
    let mut i = (seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407) >> 33) as usize % PHRASES.len();
    if Some(i) == derniere {
        i = (i + 1) % PHRASES.len();
    }
    (PHRASES[i].replace("{nom}", nom).replace("{periode}", periode), i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrases_valides() {
        for p in PHRASES {
            assert!(p.contains("{nom}") && p.contains("{periode}"), "{p}");
        }
        let mut v: Vec<_> = PHRASES.to_vec();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), PHRASES.len(), "pas de doublon");
    }

    #[test]
    fn remplissage_et_non_repetition() {
        let (t, i) = pick(7, None, "Paul M.", "cette semaine");
        assert!(t.contains("Paul M.") && t.contains("cette semaine") && !t.contains('{'));
        for seed in 0..200 {
            assert_ne!(pick(seed, Some(i), "x", "y").1, i);
        }
    }
}
