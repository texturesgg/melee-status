//! Clean-room canonical Melee external CSS character ID (`CKIND_*`) and stage
//! ID (`stkind`) slug and display-name lookup tables.

/// Maps a canonical Melee external CSS character ID (`CKIND_*`, matching `.slp`)
/// to its stable lowercase MEP-2 slug.
#[must_use]
pub fn character_slug(ckind: u16) -> Option<&'static str> {
    Some(match ckind {
        0 => "captain-falcon",
        1 => "donkey-kong",
        2 => "fox",
        3 => "game-and-watch",
        4 => "kirby",
        5 => "bowser",
        6 => "link",
        7 => "luigi",
        8 => "mario",
        9 => "marth",
        10 => "mewtwo",
        11 => "ness",
        12 => "peach",
        13 => "pikachu",
        14 => "ice-climbers",
        15 => "jigglypuff",
        16 => "samus",
        17 => "yoshi",
        18 => "zelda",
        19 => "sheik",
        20 => "falco",
        21 => "young-link",
        22 => "dr-mario",
        23 => "roy",
        24 => "pichu",
        25 => "ganondorf",
        26 => "master-hand",
        27 => "wireframe-male",
        28 => "wireframe-female",
        29 => "giga-bowser",
        30 => "crazy-hand",
        31 => "sandbag",
        32 => "popo",
        _ => return None,
    })
}

/// Maps a canonical Melee external CSS character ID (`CKIND_*`) to its display name.
#[must_use]
pub fn character_name(ckind: u16) -> Option<&'static str> {
    Some(match ckind {
        0 => "Captain Falcon",
        1 => "Donkey Kong",
        2 => "Fox",
        3 => "Mr. Game & Watch",
        4 => "Kirby",
        5 => "Bowser",
        6 => "Link",
        7 => "Luigi",
        8 => "Mario",
        9 => "Marth",
        10 => "Mewtwo",
        11 => "Ness",
        12 => "Peach",
        13 => "Pikachu",
        14 => "Ice Climbers",
        15 => "Jigglypuff",
        16 => "Samus",
        17 => "Yoshi",
        18 => "Zelda",
        19 => "Sheik",
        20 => "Falco",
        21 => "Young Link",
        22 => "Dr. Mario",
        23 => "Roy",
        24 => "Pichu",
        25 => "Ganondorf",
        26 => "Master Hand",
        27 => "Male Wireframe",
        28 => "Female Wireframe",
        29 => "Giga Bowser",
        30 => "Crazy Hand",
        31 => "Sandbag",
        32 => "Popo",
        _ => return None,
    })
}

/// Maps a canonical Melee stage ID (`stkind`) to `(slug, display_name)`.
#[must_use]
pub fn stage_info(stkind: u16) -> Option<(&'static str, &'static str)> {
    Some(match stkind {
        2 => ("fountain-of-dreams", "Fountain of Dreams"),
        3 => ("pokemon-stadium", "Pokemon Stadium"),
        4 => ("princess-peachs-castle", "Princess Peach's Castle"),
        5 => ("kongo-jungle", "Kongo Jungle"),
        6 => ("brinstar", "Brinstar"),
        7 => ("corneria", "Corneria"),
        8 => ("yoshis-story", "Yoshi's Story"),
        9 => ("onett", "Onett"),
        10 => ("mute-city", "Mute City"),
        11 => ("rainbow-cruise", "Rainbow Cruise"),
        12 => ("jungle-japes", "Jungle Japes"),
        13 => ("great-bay", "Great Bay"),
        14 => ("hyrule-temple", "Hyrule Temple"),
        15 => ("brinstar-depths", "Brinstar Depths"),
        16 => ("yoshis-island", "Yoshi's Island"),
        17 => ("green-greens", "Green Greens"),
        18 => ("fourside", "Fourside"),
        19 => ("mushroom-kingdom", "Mushroom Kingdom"),
        20 => ("mushroom-kingdom-ii", "Mushroom Kingdom II"),
        22 => ("venom", "Venom"),
        23 => ("poke-floats", "Poke Floats"),
        24 => ("big-blue", "Big Blue"),
        25 => ("icicle-mountain", "Icicle Mountain"),
        27 => ("flat-zone", "Flat Zone"),
        28 => ("dream-land", "Dream Land"),
        29 => ("yoshis-island-64", "Yoshi's Island (64)"),
        30 => ("kongo-jungle-64", "Kongo Jungle (64)"),
        31 => ("battlefield", "Battlefield"),
        32 => ("final-destination", "Final Destination"),
        _ => return None,
    })
}
