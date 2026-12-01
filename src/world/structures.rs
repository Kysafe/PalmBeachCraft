//! Silnik struktur — budowle w generatorze świata (etap 4a).
//!
//! Wzór jak u kopalń (`biome_gen::mineshaft_block`): pełny determinizm
//! z world-coords. Każdy chunk sam pyta „które struktury na mnie nachodzą?"
//! i wstawia tylko swoje bloki — bez stanu dzielonego, bez kolejności,
//! bezpiecznie przy równoległym generowaniu.
//!
//! # Własność (system Pan/wieśniacy)
//! Struktury zamieszkane (wioski, chaty) mają **właściwość**:
//! - `StructureOwner::Villagers` — wioska wieśniacka (domyślna),
//! - `StructureOwner::Player` — gracz jest **Panem** wioski/struktury,
//! - `StructureOwner::Abandoned` — ruiny, obiekty opuszczone.
//!
//! Stan własności żyje w `VoxelWorld::structure_meta` i jest zapisywany
//! w meta świata (`save_load::WorldMetadata::structures`), więc przetrwa
//! restart. Przyszła rozgrywka (4c: wieśniacy, daniny, reputacja) może
//! budować na `VoxelWorld::structure_owner` / `claim_structure`.

use serde::{Deserialize, Serialize};

use super::chunk::{
    column_climate, hash, Biome, Block, ChunkData, VoxelWorld, D, H, SEA_LEVEL, W,
};

// ── Bloki z katalogu (istniejące ID, append-only) ─────────────────────────
const OAK_SLAB: Block = Block(643);
const OAK_STAIRS: Block = Block(644);
const OAK_DOOR: Block = Block(635);
const GLASS: Block = Block(419);
const BARREL: Block = Block(95);
const CHEST: Block = Block(211);
const LANTERN: Block = Block(505);
const MOSSY_COBBLESTONE: Block = Block(606);
const STONE_BRICKS: Block = Block(927);

/// Bok regionu w chunkach (12 × 16 = 192 bloki). Jeden kandydat na region —
/// ok. 3 struktur na kilometr kwadratowy świata.
const REGION: i32 = 12;

// ── Własność i tożsamość struktur ─────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StructureOwner {
    /// Wioska wieśniacka — należy do wieśniaków. Fabrycznie wszystkie
    /// struktury mają tego właściciela.
    Villagers,
    /// Gracz jest Panem tej struktury/wioski.
    Player,
    /// Siła mroku — placeholder frakcji wroga wieśniaków („Czarna Kompania",
    /// klimat wiedźmiński). Celowo NIE „Pillagerzy" — nazwa jak z pozwu.
    DarkForce,
    /// Ruina lub obiekt opuszczony — bez właściciela.
    Abandoned,
}

impl StructureOwner {
    /// Nazwa frakcji do UI (PL).
    pub fn name(self) -> &'static str {
        match self {
            Self::Villagers => "Wieśniacy",
            Self::Player => "Gracz",
            Self::DarkForce => "Czarna Kompania",
            Self::Abandoned => "Opuszczone",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StructureOwnership {
    pub owner: StructureOwner,
    /// Dzień zmiany właściciela (do przyszłej rozgrywki: daniny, reputacja).
    pub claimed_day: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureKind {
    /// Wiejska studnia (spotkanie wioski 4b).
    Well,
    /// Chłopska chat — podstawa przyszłych wiosek.
    Cottage,
    /// Zrujnowana wieża — pusta, z potencjałem na loot.
    RuinedTower,
}

impl StructureKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Well => "Studnia",
            Self::Cottage => "Chłopska chata",
            Self::RuinedTower => "Zrujnowana wieża",
        }
    }

    /// Krótki klucz używany w stabilnym ID instancji.
    fn key(self) -> &'static str {
        match self {
            Self::Well => "well",
            Self::Cottage => "cottage",
            Self::RuinedTower => "tower",
        }
    }

    /// Bok footprintu w blokach (kwadrat).
    pub fn footprint(self) -> i32 {
        match self {
            Self::Well => 5,
            Self::Cottage => 9,
            Self::RuinedTower => 7,
        }
    }

    /// Właściciel domyślny przy generacji — fabrycznie wszystkie struktury
    /// należą do wieśniaków (zmiana właściciela to warstwa rozgrywki).
    pub fn default_owner(self) -> StructureOwner {
        StructureOwner::Villagers
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StructureInstance {
    pub kind: StructureKind,
    /// Lewy-górny narożnik footprintu (world x).
    pub ox: i32,
    /// Lewy-górny narożnik footprintu (world z).
    pub oz: i32,
    /// Wysokość posadzki (world y, z `climate_at`).
    pub base_y: i32,
    /// Rotacja 0..=3 (o 90°).
    pub rot: u8,
    /// Stabilne ID — np. `cottage:1234:-567`. Klucz zapisu własności.
    pub id: String,
}

impl StructureInstance {
    /// Czy punkt world (x, z) leży w obszarze tej struktury.
    pub fn contains(&self, x: i32, z: i32) -> bool {
        let fp = self.kind.footprint();
        x >= self.ox && x < self.ox + fp && z >= self.oz && z < self.oz + fp
    }
}

// ── Nazwy wiosek — „Typ / Poziom / Klan", np. „Kamienna Osada Rogale" ──────
// Pod system relacji: dary do nazwanej wioski, handlarze, poziom rozwoju.
// Klucz stabilny dla zapisów/API to `StructureInstance::id`.

/// Poziomy rozwoju (0..=3) — żeńskie, dla zgody z typem („Kamienna Osada").
/// Na razie deterministyczny z pozycji; system relacji/rozwoju może je
/// podnosić (np. za liczbę chat).
const VILLAGE_LEVELS: [&str; 4] = ["Osada", "Wioska", "Warownia", "Stolica"];

/// Klany/rodziny osadników — trzeci człon nazwy („losowa nazwa").
const VILLAGE_CLANS: [&str; 16] = [
    "Rogale",
    "Bartnicy",
    "Kowale",
    "Myśliwi",
    "Traperzy",
    "Rybacy",
    "Drwale",
    "Młynarze",
    "Garncarze",
    "Tkacze",
    "Piekarze",
    "Kamieniarze",
    "Stolarze",
    "Pszczelarze",
    "Wędrowcy",
    "Kupcy",
];

/// Poziom rozwoju wioski 0..=3 (patrz `VILLAGE_LEVELS`).
pub fn village_level(inst: &StructureInstance) -> u8 {
    (hash(inst.ox as i64, 0x564C_5631, inst.oz as i64, 0x564C_5631) % 4) as u8
}

/// Klan/rodzina wioski — deterministyczny z pozycji.
pub fn village_clan(inst: &StructureInstance) -> &'static str {
    VILLAGE_CLANS[(hash(inst.ox as i64, 0x4B4C_414E, inst.oz as i64, 0x4B4C_414E)
        % VILLAGE_CLANS.len() as u64) as usize]
}

/// Typ wioski — kobiece przymiotniki (zgoda z poziomem: „Kamienna Osada").
/// Wyprowadzony z terenu w miejscu wioski: niziny przy wodzie „Rybacka",
/// biomy skaliste „Kamienna", górskie „Górska" itd.
pub fn village_type(seed: u64, inst: &StructureInstance) -> &'static str {
    let fp = inst.kind.footprint();
    let c = column_climate(seed, inst.ox + fp / 2, inst.oz + fp / 2);
    if c.height < SEA_LEVEL + 5 {
        return "Rybacka"; // nisko przy wodzie — pomosty/doki
    }
    match c.biome {
        Biome::Mountains | Biome::SnowyMountains | Biome::WindsweptHills => "Górska",
        Biome::StonyPeaks
        | Biome::AlpineMeadow
        | Biome::Desert
        | Biome::Dunes
        | Biome::Badlands
        | Biome::Canyon
        | Biome::Volcanic => "Kamienna",
        Biome::SnowyPlains | Biome::Tundra | Biome::IceSpikes | Biome::SnowyTaiga => "Śnieżna",
        Biome::Taiga
        | Biome::Forest
        | Biome::BirchForest
        | Biome::DarkForest
        | Biome::CherryGrove => "Leśna",
        Biome::Swamp | Biome::Bog => "Bagnista",
        Biome::Jungle | Biome::SparseJungle => "Zielona",
        Biome::Ocean | Biome::DeepOcean => "Rybacka",
        Biome::Plains | Biome::FlowerFields | Biome::Steppe | Biome::Savanna => "Polna",
    }
}

/// Nazwa wioski w formacie „Typ Poziom Klan" — np. „Kamienna Osada Rogale".
/// To adres dla systemu relacji (dary, handlarze); stabilny klucz to
/// `StructureInstance::id` (nazwa zależy od terenu świata).
pub fn village_name(seed: u64, inst: &StructureInstance) -> String {
    format!(
        "{} {} {}",
        village_type(seed, inst),
        VILLAGE_LEVELS[village_level(inst) as usize],
        village_clan(inst)
    )
}

/// Wyświetlana nazwa struktury. Chaty i studnia to centra wiosek — noszą
/// pełną nazwę wioski; wieże to ruiny rodziny, która tu mieszkała.
pub fn structure_name(seed: u64, inst: &StructureInstance) -> String {
    match inst.kind {
        StructureKind::Well | StructureKind::Cottage => village_name(seed, inst),
        StructureKind::RuinedTower => {
            format!("Ruiny — {} {}", village_type(seed, inst), village_clan(inst))
        }
    }
}

// ── Własność — API na VoxelWorld ──────────────────────────────────────────

impl VoxelWorld {
    /// Właściciel struktury (domyślny, jeśli nikt nie przejął).
    pub fn structure_owner(&self, inst: &StructureInstance) -> StructureOwner {
        self.structure_meta
            .get(&inst.id)
            .map(|m| m.owner)
            .unwrap_or_else(|| inst.kind.default_owner())
    }

    /// Przejmij strukturę (np. gracz zostaje Panem wioski).
    pub fn claim_structure(&mut self, inst: &StructureInstance, owner: StructureOwner, day: u64) {
        self.structure_meta.insert(
            inst.id.clone(),
            StructureOwnership {
                owner,
                claimed_day: day,
            },
        );
    }
}

// ── Scheduler regionalny (determinizm z world-coords) ─────────────────────

/// Instancja struktury dla regionu (rx, rz) — albo brak.
fn region_instance(seed: u64, rx: i32, rz: i32) -> Option<StructureInstance> {
    let h = hash(rx as i64, 0x5354_5231, rz as i64, seed ^ 0x5354_5231);
    // ~75% regionów ma strukturę.
    if h % 100 >= 75 {
        return None;
    }
    let kind = match (h >> 8) % 5 {
        0 | 1 => StructureKind::Cottage,
        2 | 3 => StructureKind::Well,
        _ => StructureKind::RuinedTower,
    };
    let fp = kind.footprint();
    let span = REGION * W as i32 - fp;
    let ox = rx * REGION * W as i32 + ((h >> 16) as i32).rem_euclid(span);
    let oz = rz * REGION * D as i32 + ((h >> 28) as i32).rem_euclid(span);

    // Kotwica terenowa: środek footprintu.
    let climate = column_climate(seed, ox + fp / 2, oz + fp / 2);
    if matches!(
        climate.biome,
        Biome::Ocean | Biome::DeepOcean | Biome::Volcanic
    ) {
        return None;
    }
    // Nie na plaży ani w wodzie.
    if climate.height <= SEA_LEVEL + 1 {
        return None;
    }
    // Pustynne biomy dostaną własne budowle (4b) — na razie pomijamy.
    if matches!(
        climate.biome,
        Biome::Desert | Biome::Dunes | Biome::Badlands | Biome::Canyon | Biome::IceSpikes
    ) && kind != StructureKind::RuinedTower
    {
        return None;
    }
    let base_y = climate.height as i32;
    let rot = ((h >> 36) % 4) as u8;
    let id = format!("{}:{}:{}", kind.key(), ox, oz);
    Some(StructureInstance {
        kind,
        ox,
        oz,
        base_y,
        rot,
        id,
    })
}

/// Wszystkie struktury, których footprint nachodzi na chunk (cx, cz).
/// Sprawdzane regiony otaczające — struktura z regionu sąsiedniego może
/// wystawać na nasz chunk.
pub fn structures_for_chunk(seed: u64, cx: i32, cz: i32) -> Vec<StructureInstance> {
    let rcx = cx.div_euclid(REGION);
    let rcz = cz.div_euclid(REGION);
    let chx0 = cx * W as i32;
    let chx1 = chx0 + W as i32;
    let chz0 = cz * D as i32;
    let chz1 = chz0 + D as i32;
    let mut out = Vec::new();
    for rrx in (rcx - 1)..=(rcx + 1) {
        for rrz in (rcz - 1)..=(rcz + 1) {
            if let Some(inst) = region_instance(seed, rrx, rrz) {
                let fp = inst.kind.footprint();
                if inst.ox < chx1
                    && inst.ox + fp > chx0
                    && inst.oz < chz1
                    && inst.oz + fp > chz0
                {
                    out.push(inst);
                }
            }
        }
    }
    out
}

/// Która struktura (o ile jakaś) zawiera blok (x, z) — do systemu własności
/// i przyszłego UI „Pan wioski".
pub fn structure_at(seed: u64, x: i32, z: i32) -> Option<StructureInstance> {
    let rcx = x.div_euclid(REGION);
    let rcz = z.div_euclid(REGION);
    for rrx in (rcx - 1)..=rcx {
        for rrz in (rcz - 1)..=rcz {
            if let Some(inst) = region_instance(seed, rrx, rrz) {
                if inst.contains(x, z) {
                    return Some(inst);
                }
            }
        }
    }
    None
}

// ── Umieszczanie bloków (cross-chunk) ─────────────────────────────────────

/// Zapisz blok, jeśli (wx, y, wz) należy do tego chunka — reszta struktury
/// powstanie przy generowaniu sąsiednich chunków (ten sam wzór dla wszystkich).
fn put(chunk: &mut ChunkData, wx: i32, y: i32, wz: i32, b: Block) {
    let lx = wx - chunk.cx * W as i32;
    let lz = wz - chunk.cz * D as i32;
    if (0..W as i32).contains(&lx) && (0..D as i32).contains(&lz) && y >= 0 && y < H as i32 {
        chunk.set(lx as usize, y as usize, lz as usize, b);
    }
}

/// Pozycja world komórki lokalnej footprintu z rotacją.
fn world_of(inst: &StructureInstance, lx: i32, lz: i32) -> (i32, i32) {
    let fp = inst.kind.footprint();
    let (rx, rz) = rot_offset(lx, lz, fp, inst.rot);
    (inst.ox + rx, inst.oz + rz)
}

/// Rotacja 0..=3 wokół lewego-górnego narożnika kwadratu fp × fp.
fn rot_offset(lx: i32, lz: i32, fp: i32, rot: u8) -> (i32, i32) {
    match rot & 3 {
        0 => (lx, lz),
        1 => (lz, fp - 1 - lx),
        2 => (fp - 1 - lx, fp - 1 - lz),
        _ => (fp - 1 - lz, lx),
    }
}

/// Wyrównaj plac: fundament do base_y, powierzchnia nad placem wyczyszczona.
fn flatten_pad(chunk: &mut ChunkData, inst: &StructureInstance) {
    let fp = inst.kind.footprint();
    for lx in 0..fp {
        for lz in 0..fp {
            let (wx, wz) = world_of(inst, lx, lz);
            for y in (inst.base_y - 4)..inst.base_y {
                put(chunk, wx, y, wz, Block::COBBLESTONE);
            }
            for y in inst.base_y..(inst.base_y + 9) {
                put(chunk, wx, y, wz, Block::AIR);
            }
        }
    }
}

// ── Budowniczowie ─────────────────────────────────────────────────────────

/// Wstaw całą strukturę do chunka (tylko widoczne w nim komórki).
pub fn place_structures(chunk: &mut ChunkData, seed: u64) {
    for inst in structures_for_chunk(seed, chunk.cx, chunk.cz) {
        flatten_pad(chunk, &inst);
        match inst.kind {
            StructureKind::Well => {
                build_well(chunk, &inst);
                build_pier(chunk, &inst, seed);
            }
            StructureKind::Cottage => {
                build_cottage(chunk, &inst);
                build_pier(chunk, &inst, seed);
            }
            StructureKind::RuinedTower => build_ruined_tower(chunk, &inst),
        }
    }
}

/// Kierunek do najbliższej wody: (oś x, oś z, dystans od krawędzi placu) —
/// deterministyczny tie-break hashem. Woda = kolumna z terenem poniżej
/// poziomu morza (`column_climate`).
fn water_direction(seed: u64, inst: &StructureInstance) -> Option<(i32, i32, i32)> {
    let fp = inst.kind.footprint();
    let cx = inst.ox + fp / 2;
    let cz = inst.oz + fp / 2;
    let h = hash(inst.ox as i64, 0x5049_4552, inst.oz as i64, seed ^ 0x5049_4552);
    let dirs = [(1i32, 0i32), (0, 1), (-1, 0), (0, -1)];
    let mut best: Option<(i32, i32, i32)> = None;
    for i in 0..4 {
        let (dx, dz) = dirs[((h % 4) as usize + i) % 4];
        // Skanuj od krawędzi placu do 24 bloków dalej.
        for dist in 1..=24 {
            let px = cx + dx * (fp / 2 + dist);
            let pz = cz + dz * (fp / 2 + dist);
            let c = column_climate(seed, px, pz);
            if c.height < SEA_LEVEL {
                // Potrzeba ≥3 kolumn wody w rzędzie — to nie kałuża.
                let open = (0..3).all(|k| {
                    column_climate(seed, px + dx * k, pz + dz * k).height < SEA_LEVEL
                });
                if open {
                    if best.is_none() {
                        best = Some((dx, dz, dist));
                    }
                    break;
                }
            }
        }
    }
    best
}

/// Pomost z desek nad wodą (dla wiosek przy wybrzeżu): pokład na wysokości
/// morza + 1, filary co 3 bloki, latarnia na końcu. Nadaje się jako miejsce
/// przyszłego respawnu/spotkań wieśniaków.
fn build_pier(chunk: &mut ChunkData, inst: &StructureInstance, seed: u64) {
    let Some((dx, dz, dist)) = water_direction(seed, inst) else {
        return;
    };
    let fp = inst.kind.footprint();
    let cx = inst.ox + fp / 2;
    let cz = inst.oz + fp / 2;
    let deck_y = SEA_LEVEL as i32 + 1;
    let h = hash(inst.ox as i64, 0x5049_4553, inst.oz as i64, seed ^ 0x5049_4552);
    let len = 8 + (h % 5) as i32; // 8..=12
    // Start tuż przed wodą (2 komórki zejścia na brzeg).
    let start = fp / 2 + dist - 2;
    for k in 0..len {
        let px = cx + dx * (start + k);
        let pz = cz + dz * (start + k);
        for w in 0..2 {
            let (wx, wz) = if dx != 0 { (px, pz + w) } else { (px + w, pz) };
            // Pokład tylko nad wodą albo na zejściu na brzeg — nigdy nie
            // wchodzimy w wyższy ląd.
            let over_water = column_climate(seed, wx, wz).height < SEA_LEVEL;
            if !over_water && k >= 2 {
                continue;
            }
            put(chunk, wx, deck_y, wz, Block::OAK_PLANKS);
            if k % 3 == 0 {
                // Filar sięgający w głąb wody.
                for dy in 1..=3 {
                    put(chunk, wx, deck_y - dy, wz, Block::LOG);
                }
            }
        }
    }
    // Latarnia na końcu pomostu.
    let ex = cx + dx * (start + len - 1);
    let ez = cz + dz * (start + len - 1);
    put(chunk, ex, deck_y + 1, ez, LANTERN);
}

/// Wiejska studnia 5×5: brukowany rynień, woda, słupki, dach i latarnia.
fn build_well(chunk: &mut ChunkData, inst: &StructureInstance) {
    let b = inst.base_y;
    // Podłoga z bruku.
    for lx in 0..5 {
        for lz in 0..5 {
            let (wx, wz) = world_of(inst, lx, lz);
            put(chunk, wx, b - 1, wz, Block::COBBLESTONE);
        }
    }
    // Rynień: obwódka z bruku, w wodzie w środku 3×3.
    for lx in 0..5 {
        for lz in 0..5 {
            let (wx, wz) = world_of(inst, lx, lz);
            let border = lx == 0 || lx == 4 || lz == 0 || lz == 4;
            put(
                chunk,
                wx,
                b,
                wz,
                if border {
                    Block::COBBLESTONE
                } else {
                    Block::WATER
                },
            );
        }
    }
    // Słupki w narożnikach + dach z desek i latarnia pod nim.
    for (px, pz) in [(0i32, 0i32), (4, 0), (0, 4), (4, 4)] {
        let (wx, wz) = world_of(inst, px, pz);
        put(chunk, wx, b + 1, wz, Block::OAK_PLANKS);
        put(chunk, wx, b + 2, wz, Block::OAK_PLANKS);
    }
    for lx in 0..5 {
        for lz in 0..5 {
            let (wx, wz) = world_of(inst, lx, lz);
            put(chunk, wx, b + 3, wz, OAK_SLAB);
        }
    }
    let (wx, wz) = world_of(inst, 2, 2);
    put(chunk, wx, b + 2, wz, LANTERN);
}

/// Chłopska chata 9×9: fundament z bruku, ściany z desek z oknami,
/// dach schodkowy, drzwi i skromne umeblowanie.
fn build_cottage(chunk: &mut ChunkData, inst: &StructureInstance) {
    let b = inst.base_y;
    // Posadzka.
    for lx in 0..9 {
        for lz in 0..9 {
            let (wx, wz) = world_of(inst, lx, lz);
            put(chunk, wx, b, wz, Block::OAK_PLANKS);
        }
    }
    // Ściany: słupki w narożnikach, deski między nimi, okna na +2.
    for lx in 0..9 {
        for lz in 0..9 {
            let border = lx == 0 || lx == 8 || lz == 0 || lz == 8;
            if !border {
                continue;
            }
            let (wx, wz) = world_of(inst, lx, lz);
            let corner = (lx == 0 || lx == 8) && (lz == 0 || lz == 8);
            for y in 1..=3 {
                let block = if corner {
                    Block::LOG
                } else if y == 2 && (lx + lz) % 3 == 1 {
                    GLASS
                } else if y == 2 && (lx == 4 || lz == 4) {
                    // Miejsce na okna osiowe.
                    GLASS
                } else {
                    Block::OAK_PLANKS
                };
                put(chunk, wx, b + y, wz, block);
            }
        }
    }
    // Wejście: ściana południowa (lz = 8) — wyrwa z drzwiami.
    let (dx, dz) = world_of(inst, 4, 8);
    put(chunk, dx, b + 1, dz, OAK_DOOR);
    put(chunk, dx, b + 2, dz, Block::AIR);
    put(chunk, dx, b + 3, dz, Block::OAK_PLANKS);
    // Dach schodkowy z desek.
    for step in 0..4 {
        let inset = step;
        for lx in inset..(9 - inset) {
            for lz in inset..(9 - inset) {
                let edge = lx == inset
                    || lx == 8 - inset
                    || lz == inset
                    || lz == 8 - inset;
                let (wx, wz) = world_of(inst, lx, lz);
                let y = b + 4 + step;
                if step == 3 || edge {
                    put(chunk, wx, y, wz, OAK_STAIRS);
                } else {
                    put(chunk, wx, y, wz, Block::AIR);
                }
            }
        }
    }
    // Umeblowanie: warsztat, beczka, skrzynia (loot w 4c) i pochodnia.
    let (wx, wz) = world_of(inst, 1, 1);
    put(chunk, wx, b + 1, wz, Block::CRAFTING_TABLE);
    let (wx, wz) = world_of(inst, 7, 1);
    put(chunk, wx, b + 1, wz, BARREL);
    let (wx, wz) = world_of(inst, 1, 7);
    put(chunk, wx, b + 1, wz, CHEST);
    let (wx, wz) = world_of(inst, 7, 7);
    put(chunk, wx, b + 2, wz, Block::TORCH);
}

/// Zrujnowana wieża 7×7: kamienne ściany z dziurami (hash world-coords),
/// gruz w środku — deterministycznie „zniszczona".
fn build_ruined_tower(chunk: &mut ChunkData, inst: &StructureInstance) {
    let b = inst.base_y;
    // Podłoga z bruku i gruz.
    for lx in 0..7 {
        for lz in 0..7 {
            let (wx, wz) = world_of(inst, lx, lz);
            put(chunk, wx, b - 1, wz, Block::COBBLESTONE);
            let wall = lx == 0 || lx == 6 || lz == 0 || lz == 6;
            if !wall {
                let debris = hash(wx as i64, 0xDEB1, wz as i64, 0x5452_4F57);
                if debris % 5 == 0 {
                    put(chunk, wx, b, wz, Block::PEBBLES);
                }
            }
        }
    }
    // Ściany: wysokość i stan z hashu world-coords (dziury = ruina).
    for lx in 0..7 {
        for lz in 0..7 {
            let wall = lx == 0 || lx == 6 || lz == 0 || lz == 6;
            if !wall {
                continue;
            }
            let (wx, wz) = world_of(inst, lx, lz);
            let h = hash(wx as i64, 0x5452_4F58, wz as i64, 0x5452_4F57);
            let top = 2 + (h % 4) as i32; // 2..=5
            for y in 1..=top {
                if h % 7 == 0 {
                    continue; // dziura w murze
                }
                let block = match (h >> 4) % 6 {
                    0 => MOSSY_COBBLESTONE,
                    1 => STONE_BRICKS,
                    2 => Block::STONE,
                    _ => Block::COBBLESTONE,
                };
                put(chunk, wx, b + y, wz, block);
            }
        }
    }
    // Skrzynia z potencjalnym łupem w środku (loot w 4c).
    let (wx, wz) = world_of(inst, 3, 3);
    put(chunk, wx, b, wz, CHEST);
}

// ── Testy ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_are_deterministic() {
        let a: Vec<String> = structures_for_chunk(0xC0FFEE, 2, 3)
            .iter()
            .map(|i| i.id.clone())
            .collect();
        let b: Vec<String> = structures_for_chunk(0xC0FFEE, 2, 3)
            .iter()
            .map(|i| i.id.clone())
            .collect();
        assert_eq!(a, b, "ten sam seed musi dawać te same struktury");
    }

    #[test]
    fn rotation_covers_all_corners() {
        // Dwa różne punkty + 4 rotacje = 8 jednoznacznych pozycji.
        let mut seen = std::collections::HashSet::new();
        for rot in 0..4u8 {
            seen.insert(rot_offset(1, 0, 5, rot));
            seen.insert(rot_offset(0, 1, 5, rot));
        }
        assert_eq!(seen.len(), 8, "rotacje muszą być wzajemnie jednoznaczne");
    }

    #[test]
    fn put_clips_to_chunk() {
        let mut chunk = ChunkData::new(0, 0);
        put(&mut chunk, 999, 5, 5, Block::STONE); // poza chunkiem — ignorowany
        put(&mut chunk, 3, 5, 5, Block::STONE);
        assert_eq!(chunk.get(3, 5, 5), Block::STONE);
    }

    #[test]
    fn ownership_default_and_claim() {
        let mut world = VoxelWorld::new(0xC0FFEE, std::collections::BTreeMap::new());
        let inst = StructureInstance {
            kind: StructureKind::Cottage,
            ox: 16,
            oz: 32,
            base_y: 100,
            rot: 0,
            id: "cottage:16:32".to_string(),
        };
        assert_eq!(world.structure_owner(&inst), StructureOwner::Villagers);
        world.claim_structure(&inst, StructureOwner::Player, 7);
        assert_eq!(world.structure_owner(&inst), StructureOwner::Player);
        // Placeholder frakcji wroga — Czarna Kompania.
        world.claim_structure(&inst, StructureOwner::DarkForce, 9);
        assert_eq!(world.structure_owner(&inst), StructureOwner::DarkForce);
        assert_eq!(StructureOwner::DarkForce.name(), "Czarna Kompania");
    }

    #[test]
    fn structure_names_are_stable() {
        let inst = StructureInstance {
            kind: StructureKind::Cottage,
            ox: 16,
            oz: 32,
            base_y: 100,
            rot: 0,
            id: "cottage:16:32".to_string(),
        };
        // Stabilność + format „Typ Poziom Klan" (3 człony).
        assert_eq!(structure_name(1, &inst), structure_name(1, &inst));
        assert_eq!(structure_name(1, &inst), village_name(1, &inst));
        let name = structure_name(1, &inst);
        let parts: Vec<&str> = name.split(' ').collect();
        assert_eq!(parts.len(), 3);
        assert!(["Osada", "Wioska", "Warownia", "Stolica"].contains(&parts[1]));
        assert!(["Rogale", "Bartnicy", "Kowale", "Kupcy"].contains(&parts[2]) || !parts[2].is_empty());
        // Wieża — ruiny rodziny, też 3 człony po „Ruiny — ".
        let tower = StructureInstance {
            kind: StructureKind::RuinedTower,
            ox: 24,
            oz: 24,
            base_y: 130,
            rot: 0,
            id: "tower:24:24".to_string(),
        };
        assert!(structure_name(1, &tower).starts_with("Ruiny — "));
    }
}
