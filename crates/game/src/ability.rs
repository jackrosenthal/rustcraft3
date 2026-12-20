//! Abilities: casting (orders, range, cast point, mana, cooldown), buffs and auras, and
//! the effects of each ability code.  Field meanings come from AbilityMetaData.slk.

use w3_jass::Vm;

use crate::event_ids::*;
use crate::objects::{Id, id_from_str};
use crate::types::*;
use crate::world::World;
use crate::codes;

/// How an ability's order is aimed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Targeting {
    None,
    Unit,
    Point,
    UnitOrPoint,
    Passive,
}

/// Buffs abilities give when their BuffID names none (their classes' defaults: 'Bpxf'
/// for Phoenix Fire, 'Bdef' for Defend's CBuffDefense, 'BHav' for Avatar's CBuffAvatar,
/// whose icon its Hero shows).
pub fn default_buff(code: &str) -> Option<&'static str> {
    match code {
        codes::ability::MOUNTAIN_KING_AVATAR => Some(codes::buff::AVATAR),
        codes::ability::PHOENIX_FIRE => Some(codes::buff::PHOENIX_FIRE),
        codes::ability::DEFEND => Some(codes::buff::SCROLL_OF_PROTECTION),
        _ => None,
    }
}

/// The orders built into ability classes (each class's vf194, its code its vf7) whose
/// abilities have no order string in their func data, or one the class does not answer
/// to (measured: a Dread Lord's Inferno is refused as "inferno", its func data's, and
/// taken as "dreadlordinferno", its class's).
const BUILT_IN_ORDERS: &[(&str, i32)] = &[
    (codes::ability::DREADLORD_INFERNO, 852224), // CAbilityDreadLordInferno
    (codes::ability::ANIMATE_DEAD_CREEP, 852246), // CAbilityCreepAnimateDead
    (codes::ability::BREATH_OF_FROST_CREEP, 852560), // CAbilityBreathOfFrost
    (codes::ability::SUMMON_HEADHUNTER_ITEM, 852573), // CAbilitySpiritTroll
    (codes::ability::ABSORB_MANA, 852529), // CAbilityAbsorb
    (codes::ability::AVENGER_FORM, 852531), // CAbilityAvengerForm
    (codes::ability::SACRIFICE_ACOLYTE, 852201), // CAbilitySacrificialLamb
    (codes::ability::REINCARNATION_CREEP, 852251), // CAbilityCreepReincarnation
    (codes::ability::DEMON_HUNTER_EVASION, 852172), // CAbilityEvasion
    (codes::ability::COLD_ARROWS, 852244), // CAbilityColdArrows
    (codes::ability::BLOOD_MAGE_SIPHON_MANA, 852487), // CAbilityDrain
    (codes::ability::ORB_OF_DARKNESS_BLACK_ARROW, 852577), // CAbilityBlackArrowSpell
    (codes::ability::PIT_LORD_CLEAVING_ATTACK, 852582), // CAbilityCleavingAttack
    (codes::ability::BREWMASTER_DRUNKEN_BRAWLER, 852584), // CAbilityDrunkenBrawler
    // (Summon Lava Spawn's func data names "slimemonster", no order: the original's
    // button gives lavamonster.)
    (codes::ability::FIRELORD_SUMMON_LAVA_SPAWN, 852667), // CAbilityLavaMonster
    (codes::ability::DARK_PORTAL, 852229), // CAbilityDarkPortal
    (codes::ability::FIRE_BOLT, 852231), // CAbilityFireBolt
    (codes::ability::FINGER_OF_DEATH, 852230), // CAbilityFingerOfDeath
    (codes::ability::FACTORY, 852655), // CAbilityFactory
    (codes::ability::EXCHANGE_GOLD_FOR_LUMBER, 852233), // CAbilityNeutralG2L
    (codes::ability::EXCHANGE_LUMBER_FOR_GOLD, 852234), // CAbilityNeutralL2G
    (codes::ability::PERMANENT_IMMOLATION, 852236), // CAbilityPermImmolation
    (codes::ability::PRESERVATION, 852568), // CAbilityPreservation
    (codes::ability::RAIN_OF_CHAOS, 852237), // CAbilityRainOfChaos
    (codes::ability::SANCTUARY, 852569), // CAbilitySanctuary
    (codes::ability::SPELL_SHIELD_AOE, 852572), // CAbilitySpellShieldAoe
    (codes::ability::SPY, 852235), // CAbilityNeutralSpies
    (codes::ability::SPELL_SHIELD, 852571), // CAbilitySpellShield
    (codes::ability::SUBMERGE_MYRMIDON, 852604), // CAbilitySubmerge
    (codes::ability::BLADE_MASTER_CRITICAL_STRIKE, 852120), // CAbilityCriticalStrike
    (codes::ability::CHIEFTAIN_REINCARNATION, 852124), // CAbilityReincarnation
    (codes::ability::SHADOW_HUNTER_SERPENT_WARD_AOWD, 852504), // CAbilityWard
    (codes::ability::DARK_SUMMONING, 852220), // CAbilityDarkSummoning
    (codes::ability::CRYPT_LORD_SPIKED_CARAPACE, 852559), // CAbilityThornyShield
    (codes::ability::ITEM_ANTI_MAGIC_SHELL, 852186), // CAbilityAntiMagicShellInstant
    (codes::ability::ANCESTRAL_SPIRIT, 852490), // CAbilityAncestralSpirit
    (codes::ability::BARKSKIN, 852136), // CAbilityBarkskin
    (codes::ability::BALLS_OF_FIRE, 852492), // CAbilityBallsOfFire
    (codes::ability::CARGO_HOLD_DEATH, 852111), // CAbilityCargoHoldDeath
    (codes::ability::COUPLE_ARCHER, 852143), // CAbilityCoupleArcher
    (codes::ability::COUPLE_HIPPOGRYPH, 852142), // CAbilityCoupleHippogryph
    (codes::ability::COUPLE_INSTANT_ARCHER_ACOI, 852508), // CAbilityCoupleInstant
    (codes::ability::DISENCHANT_OLD, 852495), // CAbilityDisenchant
    (codes::ability::REVEAL, 852015), // CAbilityDetectAoe
    (codes::ability::DETECT_MAGIC_SENTINEL, 852070), // CAbilityMagicSentry
    (codes::ability::DEVOUR_MAGIC, 852536), // CAbilityDevourMagic
    (codes::ability::ETHEREAL, 852510), // CAbilityEthereal
    (codes::ability::EXHUME, 852538), // CAbilityExhume
    (codes::ability::ORB_OF_ANNIHILATION, 852540), // CAbilityFlamingAttack
    (codes::ability::FEEDBACK, 852475), // CAbilityFeedback
    (codes::ability::FLAK_CANNON, 852476), // CAbilityFlakCannon
    (codes::ability::FRAG_SHARDS, 852477), // CAbilityFragShards
    (codes::ability::GYROCOPTER_BOMBS, 852061), // CAbilityGyroBombs
    (codes::ability::DETECT_GYROCOPTER, 852062), // CAbilityGyroVision
    (codes::ability::IMPALING_BOLT, 852152), // CAbilityImpalingBolt
    (codes::ability::LIQUID_FIRE, 852498), // CAbilityLiquidFire
    (codes::ability::MECHANICAL_CRITTER, 852564), // CAbilityMechanicalCritter
    (codes::ability::MOON_GLAIVE, 852154), // CAbilityMoonGlaive
    (codes::ability::MAGIC_IMMUNITY, 852153), // CAbilityMagicImmunity
    (codes::ability::NEUTRAL_DETECTION_REVEAL_ABILITY, 852023), // CAbilityNeutralDetectAoe
    (codes::ability::SELECT_USER, 852566), // CAbilityNeutralInteract
    (codes::ability::PHOENIX, 852482), // CAbilityPhoenix
    (codes::ability::PERMANENT_IMMOLATION_GRAPHIC, 852567), // CAbilityPandaImmolation
    (codes::ability::ORB_OF_VENOM_POISON_ATTACK, 852661), // CAbilityPoisonDamage
    (codes::ability::POISON_ATTACK, 852016), // CAbilityPoisonAttack
    (codes::ability::PLAGUE_TOSS, 852194), // CAbilityPlagueToss
    (codes::ability::PHOENIX_FIRE, 852481), // CAbilityPhoenixFire
    (codes::ability::RETRAIN, 852471), // CAbilityRetrain
    (codes::ability::REVENGE, 852241), // CAbilityRevenge
    (codes::ability::ROCKET_ATTACK, 852472), // CAbilityBarrage
    (codes::ability::RESISTANT_SKIN, 852518), // CAbilityResistantSkin
    (codes::ability::PILLAGE, 852112), // CAbilitySalvage
    (codes::ability::SHADOW_SIGHT, 852570), // CAbilityShadowSight
    (codes::ability::SLOW_POISON, 852167), // CAbilitySlowPoison
    (codes::ability::HARDENED_SKIN, 852519), // CAbilityStoneSkin
    (codes::ability::MANA_STEAL, 852574), // CAbilitySteal
    (codes::ability::STORM_HAMMERS, 852078), // CAbilityStormHammers
    (codes::ability::LOAD_PILOT, 852080), // CAbilityTankLoadPilot
    (codes::ability::TANK_PILOT, 852081), // CAbilityTankPilot
    (codes::ability::DETECT_SHADE, 852208), // CAbilityTrueSight
    (codes::ability::VENOM_SPEARS, 852115), // CAbilityVenomSpear
    (codes::ability::PULVERIZE, 852116), // CAbilityWarStomp
];

/// The orders abilities carry in their code rather than in an order string
/// (CAbilityItemDetectAoe::vf194 for Reveal, CAbilityMeatDrop's for Drop All Corpses,
/// whose order string names no order, and the classes in BUILT_IN_ORDERS).
pub fn intrinsic_order(code: &str) -> Option<i32> {
    match code {
        codes::ability::ITEM_DETECT_AOE => Some(852270),
        codes::ability::MEAT_DROP => Some(852054),
        _ => BUILT_IN_ORDERS.iter().find(|(c, _)| *c == code).map(|(_, o)| *o),
    }
}

/// The arrow classes' orders (CAbilityFlamingArrows, CAbilityColdArrows,
/// CAbilityFlamingAttack): at a target, autocast on, autocast off.  Their func data
/// name no Orderon (Searing Arrows' Order and Unorder are its on and off; Cold Arrows,
/// Frost Arrows, and Orb of Annihilation have none), the class's base order being the
/// on (BUILT_IN_ORDERS: 852244 "coldarrows", 852540 "flamingattack"), the order before
/// it the cast at a target and the one after the off, as the order table runs.
pub fn arrow_orders(code: &str) -> Option<(i32, i32, i32)> {
    let on = match code {
        codes::ability::PRIESTESS_SEARING_ARROWS => 852174,
        codes::ability::COLD_ARROWS => 852244,
        codes::ability::ORB_OF_ANNIHILATION => 852540,
        // Black Arrow's func data names its own (blackarrow, blackarrowon, off);
        // Incinerate's names incineratearrowon for its Orderoff as well (the class
        // answers to incineratearrowoff).
        codes::ability::DARK_RANGER_BLACK_ARROW => 852578,
        codes::ability::FIRELORD_INCINERATE_ANIA => 852671,
        _ => return None,
    };
    Some((on - 1, on, on + 1))
}

/// Spells that fly to their target as a missile and take hold as it lands.
pub(crate) fn spell_flies(code: &str) -> bool {
    matches!(code, codes::ability::BREWMASTER_DRUNKEN_HAZE | codes::ability::WARDEN_SHADOW_STRIKE | codes::ability::ENSNARE | codes::ability::ALCHEMIST_ACID_BOMB | codes::ability::THUNDER_BOLT_CREEP | codes::ability::FIRE_BOLT | codes::ability::PARASITE | codes::ability::ALCHEMIST_TRANSMUTE)
}

/// Abilities whose code takes a point rather than a unit target.
fn point_target(code: &str) -> bool {
    matches!(code, codes::ability::ITEM_PLACE_MINE | codes::ability::ITEM_MONSTER_LURE | codes::ability::BLIGHT_PLACEMENT | codes::ability::BUILD_TINY_CASTLE | codes::ability::ITEM_DISPEL_AOE | codes::ability::TINKERER_SUMMON_FACTORY_LEVEL_0 | codes::ability::MONSOON | codes::ability::DETONATE | codes::ability::ITEM_DETECT_AOE | codes::ability::FLARE | codes::ability::CLOUD_OF_FOG | codes::ability::ARCH_MAGE_BLIZZARD | codes::ability::BLOOD_MAGE_FLAME_STRIKE | codes::ability::CHIEFTAIN_SHOCK_WAVE | codes::ability::DREADLORD_CARRION_SWARM | codes::ability::CRYPT_LORD_IMPALE | codes::ability::PIT_LORD_RAIN_OF_FIRE | codes::ability::WARDEN_BLINK | codes::ability::DREADLORD_INFERNO | codes::ability::FARSEER_EARTHQUAKE | codes::ability::SHADOW_HUNTER_SERPENT_WARD_AOSW | codes::ability::FARSEER_FAR_SIGHT | codes::ability::LICH_DEATH_AND_DECAY | codes::ability::KEEPER_FORCE_OF_NATURE | codes::ability::BEAST_MASTER_STAMPEDE | codes::ability::FIRELORD_VOLCANO | codes::ability::DROP | codes::ability::ROOT | codes::ability::DISPEL_MAGIC | codes::ability::DEVOUR_MAGIC | codes::ability::HEALING_WARD | codes::ability::SENTRY_WARD | codes::ability::STASIS_TRAP | codes::ability::BREWMASTER_BREATH_OF_FIRE | codes::ability::TINKERER_CLUSTER_ROCKETS_LEVEL_0 | codes::ability::DARK_PORTAL | codes::ability::RAIN_OF_CHAOS | codes::ability::ALCHEMIST_HEALING_SPRAY | codes::ability::DARK_RANGER_SILENCE | codes::ability::SEA_WITCH_TORNADO | codes::ability::BREWMASTER_DRUNKEN_HAZE)
}

/// Abilities with no target (cast instantly around the caster).
fn no_target(code: &str) -> bool {
    matches!(code, codes::ability::DEFEND | codes::ability::SHADOW_MELD | codes::ability::AVENGER_FORM | codes::ability::MAGIC_DEFENSE | codes::ability::THORNY_SHIELD_CREEP | codes::ability::CRYPT_LORD_LOCUST_SWARM | codes::ability::FRENZY | codes::ability::MEAT_DROP | codes::ability::MILITIA_CONVERSION | codes::ability::DECOUPLE | codes::ability::MANA_FLARE | codes::ability::MOUNTAIN_KING_THUNDER_CLAP | codes::ability::PALADIN_DIVINE_SHIELD | codes::ability::CHIEFTAIN_WAR_STOMP | codes::ability::BLADE_MASTER_WIND_WALK | codes::ability::BLADE_MASTER_MIRROR_IMAGE | codes::ability::MOUNTAIN_KING_AVATAR | codes::ability::DEATH_KNIGHT_ANIMATE_DEAD | codes::ability::PALADIN_RESURRECTION | codes::ability::DEMON_HUNTER_IMMOLATION | codes::ability::DEMON_HUNTER_METAMORPHOSIS | codes::ability::BLADE_MASTER_BLADESTORM | codes::ability::KEEPER_TRANQUILITY | codes::ability::PRIESTESS_STARFALL | codes::ability::SHADOW_HUNTER_VOODOOO | codes::ability::FARSEER_SPIRIT_WOLF | codes::ability::BLOOD_MAGE_PHOENIX | codes::ability::PRIESTESS_SCOUT | codes::ability::WARDEN_SPIRIT_OF_VENGEANCE | codes::ability::ARCH_MAGE_WATER_ELEMENTAL | codes::ability::WARDEN_FAN_OF_KNIVES | codes::ability::DARK_RANGER_DRAIN | codes::ability::STAND_DOWN | codes::ability::BATTLESTATIONS | codes::ability::CANNIBALIZE | codes::ability::ROAR | codes::ability::TAUNT | codes::ability::BESERK | codes::ability::BREWMASTER_STORM_EARTH_AND_FIRE | codes::ability::PIT_LORD_HOWL_OF_TERROR | codes::ability::SEA_WITCH_MANA_SHIELD | codes::ability::FIRELORD_SUMMON_LAVA_SPAWN | codes::ability::BEAST_MASTER_SUMMON_BEAR | codes::ability::BEAST_MASTER_SUMMON_QUILBEAST | codes::ability::BEAST_MASTER_SUMMON_HAWK)
}

/// Passive abilities and auras (Moon Glaive, Slow Poison, and Pillage among them,
/// their art a passive button's, PASBTN...: their buttons give no order; Cleaving
/// Attack and Drunken Brawler, whose classes have orders of their own, among them).
fn passive(code: &str) -> bool {
    matches!(code, codes::ability::MOON_GLAIVE | codes::ability::SLOW_POISON | codes::ability::PILLAGE | codes::ability::MOUNTAIN_KING_BASH | codes::ability::BLADE_MASTER_CRITICAL_STRIKE | codes::ability::DEMON_HUNTER_EVASION | codes::ability::PALADIN_DEVOTION_AURA | codes::ability::ARCH_MAGE_BRILLIANCE_AURA | codes::ability::DREADLORD_VAMPIRIC_AURA | codes::ability::CHIEFTAIN_ENDURANCE_AURA | codes::ability::PRIESTESS_TRUESHOT_AURA | codes::ability::KEEPER_THORNS_AURA | codes::ability::CAIRNE_ENDURANCE_AURA | codes::ability::CRYPT_LORD_SPIKED_CARAPACE | codes::ability::DEATH_KNIGHT_UNHOLY_AURA | codes::ability::ATTRIBUTE_MODIFIER_SKILL | codes::ability::CHIEFTAIN_REINCARNATION | codes::ability::PIT_LORD_CLEAVING_ATTACK | codes::ability::BREWMASTER_DRUNKEN_BRAWLER | codes::ability::TINKERER_ENGINEERING_UPGRADE | codes::ability::TINKERER_DEMOLISH_LEVEL_0 | codes::ability::FIRELORD_INCINERATE_ANIC)
}

/// An aura buff's timer's span (CBuff's, read: 4 seconds, twice its aura's sweep).
pub(crate) const AURA_BUFF_TIME: f32 = 4.0;

/// The buffs that show their bearer to their caster's owner (CBuffSharedVision's
/// family: vf213 `FUN_6f5304c0`).
pub(crate) const SHOWS_BEARER: [&Id; 9] = [codes::buff::id::DEVOUR, codes::buff::id::ENSNARE_BENA, codes::buff::id::ENSNARE_BENG, codes::buff::id::ENSNARE_BENS, codes::buff::id::FAERIE_FIRE, codes::buff::id::WAND_OF_SHADOWSIGHT, codes::buff::id::SHARED_VISION, codes::buff::id::WEB_BWEB, codes::buff::id::WEB_BWEA];

impl World {
    pub fn ability_code(&self, id: Id) -> String {
        self.ability_code_str(id).to_string()
    }

    /// `ability_code` without copying it.
    pub fn ability_code_str(&self, id: Id) -> &str {
        let code = self.objects.abilities.code_str(id);
        // Creep copies of hero and unit spells, with the same fields as the originals.
        match code {
            codes::ability::THUNDER_CLAP_CREEP => codes::ability::MOUNTAIN_KING_THUNDER_CLAP,
            codes::ability::BREATH_OF_FROST_CREEP => codes::ability::BREWMASTER_BREATH_OF_FIRE,
            codes::ability::DEVOUR_DRAGON_CREEP => codes::ability::DEVOUR,
            codes::ability::REINCARNATION_CREEP => codes::ability::CHIEFTAIN_REINCARNATION,
            codes::ability::ANIMATE_DEAD_CREEP => codes::ability::DEATH_KNIGHT_ANIMATE_DEAD,
            // Akama's Shadow Meld.
            codes::ability::SHADOW_MELD_AKAMA => codes::ability::SHADOW_MELD,
            // Inferno and Watery Minion, with Inferno's and Summon Water Elemental's
            // fields.
            codes::ability::INFERNO => codes::ability::DREADLORD_INFERNO,
            codes::ability::WATERY_MINION => codes::ability::ARCH_MAGE_WATER_ELEMENTAL,
            // Items with their spells' fields: Rod of Necromancy, Scepter of the Dead
            // (Animate Dead), Scroll of Resurrection, Spider Silk Broach, Flare Gun.
            codes::ability::RAISE_DEAD_ITEM => codes::ability::RAISE_DEAD,
            codes::ability::ANIMATE_DEAD => codes::ability::DEATH_KNIGHT_ANIMATE_DEAD,
            codes::ability::RESURRECTION => codes::ability::PALADIN_RESURRECTION,
            codes::ability::ITEM_WEB => codes::ability::WEB,
            codes::ability::FLARE_GUN => codes::ability::FLARE,
            _ => code,
        }
    }

    pub fn ability_level(&self, h: u32, id: Id) -> u32 {
        let Some(u) = self.unit(h) else { return 0 };
        let base = u.abilities.iter().find(|(a, _)| *a == id).map_or(0, |a| a.1.max(0) as u32);
        // An item's ability is its holder's, at level 1.
        if base == 0 && u.inventory.iter().any(|&it| it != 0 && self.item(it).is_some_and(|i| self.item_abilities(i.type_id).contains(&id))) {
            return 1;
        }
        // An ability whose research is not done does nothing yet.
        if base > 0 && !self.ability_enabled(u.owner, id) {
            return 0;
        }
        // Research raises unit spells (rlev); hero skills level by learning.
        if base > 0 && !u.is_hero {
            let code = self.ability_code(id);
            return base + self.upgrade_spell_levels(u.owner, u.type_id, &code).max(0) as u32;
        }
        base
    }

    pub fn data(&self, id: Id, field: &str, level: u32) -> f32 {
        self.objects.abilities.get(id).map_or(0.0, |a| a.level_real(field, level.max(1)))
    }

    pub fn targeting(&self, id: Id) -> Targeting {
        let code = self.ability_code(id);
        // Channel (ANcl): its target type, DataB (none, unit, point, either).
        if code == codes::ability::ILLIDAN_CHANNEL {
            return match self.data(id, "DataB", 1) as i32 {
                1 => Targeting::Unit,
                2 => Targeting::Point,
                3 => Targeting::UnitOrPoint,
                _ => Targeting::None,
            };
        }
        // (And any whose button is a passive one, PassiveButtons\PASBTN...: Spell
        // Immunity, Resistant and Hardened Skin, Vorpal Blades, Corrosive and Freezing
        // Breath, Disease Cloud, Exhume Corpses, True Sight, whose classes carry an
        // order of their own, show no order in the original: a click on one does
        // nothing.)
        let passive_art = self.objects.abilities.get(id).is_some_and(|o| o.text("Art").as_bytes().windows(14).any(|w| w.eq_ignore_ascii_case(b"passivebuttons")));
        if passive(&code) || passive_art {
            Targeting::Passive
        } else if no_target(&code) {
            Targeting::None
        } else if point_target(&code) {
            Targeting::Point
        } else if code == codes::ability::ITEM_TOWN_PORTAL {
            // A Scroll of Town Portal is aimed at a structure or at the ground (the town
            // hall nearest it: `World::item_effect`).
            Targeting::UnitOrPoint
        } else if code == codes::ability::POTION_OF_LIFE_REGEN && self.data(id, "Rng", 1) > 0.0 && self.data(id, "Area", 1) <= 0.0 {
            // Regeneration that reaches a unit, not an area (a Healing Salve's: "heals a
            // target unit"), is aimed; a Scroll of Regeneration's and the clarity
            // potions' are used at once.
            Targeting::Unit
        } else if code.starts_with("AI") && !matches!(code.as_str(), "AIil" | "AIls" | "AIhx" | "AIpg" | "AIso" | "AIdc" | "AIfb" | "AIsl" | "AIrt" | "AIco") {
            // An item's ability not listed is used at once (the potions: Healing AIh1,
            // Mana AIm1, Restoration AIre, Speed AIsp; the Scroll of Speed, AIsa, whose
            // speed reaches those around); the few cast on a unit are listed (the
            // Scepter of Mastery's AIco among them).
            Targeting::None
        } else {
            Targeting::Unit
        }
    }

    /// The order an ability answers to: Channel's (ANcl) is its DataF, Base Order ID.
    pub fn order_string(&self, a: Id) -> String {
        let Some(o) = self.objects.abilities.get(a) else { return String::new() };
        if o.text("code") == codes::ability::ILLIDAN_CHANNEL {
            let base = o.level_str("DataF", 1).trim().to_string();
            if !base.is_empty() && base != "-" && base != "_" {
                return base;
            }
        }
        // A class's own order stands for its func data's.
        if let Some(name) = intrinsic_order(o.text("code")).and_then(crate::natives::basic::order_name) {
            return name.to_string();
        }
        o.str("Order")
    }

    /// Whether the ability shows a button: Channel (ANcl) only with its Visible option
    /// (DataC 1).
    pub fn ability_visible(&self, a: Id) -> bool {
        self.ability_code_str(a) != codes::ability::ILLIDAN_CHANNEL || self.data(a, "DataC", 1) as i32 & 1 != 0
    }

    /// The unit's ability whose order string matches `order`.
    pub fn ability_for_order(&self, h: u32, order: i32) -> Option<Id> {
        if let Some(a) = self.ability_for_intrinsic_order(h, order) {
            return Some(a);
        }
        let u = self.unit(h)?;
        if let Some(a) = u.abilities.iter().map(|(a, _)| *a).find(|&a| arrow_orders(self.ability_code_str(a)).is_some_and(|o| o.0 == order)) {
            return Some(a);
        }
        let name = crate::natives::basic::order_name(order)?;
        // Gathering is an action of its own, never a cast.
        u.abilities.iter().map(|(a, _)| *a).find(|&a| {
            self.objects.abilities.get(a).is_some_and(|o| !matches!(o.str("code").as_str(), codes::ability::HARVEST | codes::ability::HARVEST_LUMBER | codes::ability::ACOLYTE_HARVEST | codes::ability::WISP_HARVEST) && (self.order_string(a).eq_ignore_ascii_case(name) || o.text("Orderon").eq_ignore_ascii_case(name)))
        })
    }

    /// How far a unit reaches from its center: its collision, or for a structure half
    /// its pathing footprint (a PathTextures\\NxN image's N cells of 32) when larger.
    pub fn unit_size(&self, u: &Unit) -> f32 {
        if !u.is_building {
            return u.collision;
        }
        let tex = self.objects.units.get(u.type_id).map(|o| o.str("pathTex")).unwrap_or_default();
        let n = tex.rsplit('\\').next().and_then(|f| f.split('x').next()).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0);
        u.collision.max(n * 16.0)
    }

    /// How far a widget reaches from its center: a unit's size, or half a
    /// destructable's pathing footprint (pathTex NxN, 32 a cell).
    pub fn widget_size(&self, h: u32) -> f32 {
        match self.handles.get(h) {
            Some(Obj::Unit(u)) => self.unit_size(u),
            Some(Obj::Destructable(d)) => {
                let tex = self.objects.destructables.get(d.type_id).map(|o| o.str("pathTex")).unwrap_or_default();
                tex.rsplit('\\').next().and_then(|f| f.split('x').next()).and_then(|v| v.trim().parse::<f32>().ok()).unwrap_or(0.0) * 16.0
            }
            _ => 0.0,
        }
    }

    /// The unit's ability with `order` built into its code.
    pub fn ability_for_intrinsic_order(&self, h: u32, order: i32) -> Option<Id> {
        let u = self.unit(h)?;
        u.abilities.iter().map(|(a, _)| *a).find(|&a| self.intrinsic_order_of(a) == Some(order))
    }

    /// An ability's built-in order.
    pub fn intrinsic_order_of(&self, a: Id) -> Option<i32> {
        intrinsic_order(&self.ability_code(a))
    }

    /// The orders that turn an ability's autocast on and off: its func data's Orderon
    /// and Orderoff, or an arrow class's own (`arrow_orders`) or a Moon Well's.  Mana
    /// Shield's are no autocast but its toggle's two sides (Activate and Deactivate Mana
    /// Shield, a left click each).
    pub fn autocast_orders(&self, a: Id) -> Option<(&str, &str)> {
        if let Some((_, on, off)) = arrow_orders(self.ability_code_str(a)) {
            return crate::natives::basic::order_name(on).zip(crate::natives::basic::order_name(off));
        }
        // A Moon Well's Replenish (CAbilityManaBattery) likewise: its func data's Order
        // "recharge" casts it, "rechargeon" and "rechargeoff" turn its autocast over.
        if self.ability_code_str(a) == codes::ability::MANA_BATTERY {
            return Some(("rechargeon", "rechargeoff"));
        }
        if self.ability_code_str(a) == codes::ability::SEA_WITCH_MANA_SHIELD {
            return None;
        }
        let o = self.objects.abilities.get(a)?;
        let (on, off) = (o.text("Orderon"), o.text("Orderoff"));
        (!on.is_empty()).then_some((on, off))
    }

    /// Whether an order name turns some autocast of the unit's on or off.
    pub fn is_autocast_toggle(&self, h: u32, name: &str) -> bool {
        self.unit(h).is_some_and(|u| u.abilities.iter().any(|&(a, _)| self.autocast_orders(a).is_some_and(|(on, off)| on.eq_ignore_ascii_case(name) || off.eq_ignore_ascii_case(name))))
    }

    /// The unit's arrow (Searing, Cold or Frost Arrows, Black Arrow, Incinerate, Orb of
    /// Annihilation) its attack on `target` fires now: one whose autocast is on, or the
    /// one it was ordered to fire at that target (its cast order, "flamingarrowstarg":
    /// one arrow, `World::arrow_order_done`).
    pub fn arrow_for_attack(&self, h: u32, a: Id, target: u32) -> bool {
        let Some(u) = self.unit(h) else { return false };
        u.autocast.contains(&a) || arrow_orders(self.ability_code_str(a)).is_some_and(|(targ, _, _)| u.order.id == targ && u.order.target == target)
    }

    /// An arrow ability's order to fire it at a target.
    pub fn arrow_order(&self, a: Id) -> Option<i32> {
        arrow_orders(self.ability_code_str(a)).map(|o| o.0)
    }

    /// Movement, attack-speed, armor, and damage factors from a unit's buffs.
    pub fn buff_mods(&self, h: u32) -> (f32, f32, f32, f32, bool, bool) {
        let Some(u) = self.unit(h) else { return (1.0, 1.0, 0.0, 1.0, false, false) };
        let (mut mv, mut atk, mut armor, mut dmg, mut stun, mut inv) = (1.0, 1.0, 0.0, 1.0, false, false);
        for b in &u.buffs {
            if b.move_factor != 0.0 {
                mv *= 1.0 + b.move_factor;
            }
            if b.attack_factor != 0.0 {
                atk *= 1.0 + b.attack_factor;
            }
            armor += b.armor;
            if b.damage_factor != 0.0 {
                dmg *= 1.0 + b.damage_factor;
            }
            stun |= b.stun;
            inv |= b.invulnerable;
        }
        (mv.max(0.0), atk.max(0.0), armor, dmg, stun, inv)
    }

    /// Whether spells last their Hero duration on a unit: Heroes, and units with
    /// Resistant Skin (Arsk), which "reduces the duration of negative spells".
    pub fn hero_duration(&self, h: u32) -> bool {
        self.unit(h).is_some_and(|u| u.is_hero || u.abilities.iter().any(|(a, _)| self.ability_code_str(*a) == codes::ability::RESISTANT_SKIN))
    }

    /// Locust (Aloc): a unit nobody selects, targets, or finds in an area.
    pub fn is_locust(&self, u: &Unit) -> bool {
        u.abilities.iter().any(|(a, _)| self.ability_code_str(*a) == codes::ability::LOCUST)
    }

    /// Invulnerable: SetUnitInvulnerable, a buff that makes it so (Divine Shield, Cyclone,
    /// a Potion of Invulnerability), or the Invulnerable ability (Avul).  Nothing attacks
    /// or targets such a unit (measured: footmen and a rifleman attacking a Paladin drop
    /// their order 0.02-0.12 s after his Divine Shield and turn on a footman beside him;
    /// they had gone on swinging at him for no damage).
    pub fn unit_invulnerable(&self, u: &Unit) -> bool {
        u.invulnerable || u.buffs.iter().any(|b| b.invulnerable) || u.abilities.iter().any(|(a, _)| self.ability_code_str(*a) == codes::ability::INVULNERABLE)
    }

    pub fn has_buff_flag(&self, h: u32, f: impl Fn(&Buff) -> bool) -> bool {
        self.unit(h).is_some_and(|u| u.buffs.iter().any(|b| f(b)))
    }

    /// Flat attack bonus from buffs (Avatar) and the life fraction stolen (Vampiric Aura).
    pub fn buff_damage_bonus(&self, h: u32) -> f32 {
        self.unit(h).map_or(0.0, |u| u.buffs.iter().map(|b| b.damage_bonus).sum())
    }

    pub fn is_magic_immune(&self, h: u32) -> bool {
        self.has_buff_flag(h, |b| b.magic_immune) || self.ability_with_code(h, codes::ability::MAGIC_IMMUNITY).is_some() || self.ability_with_code(h, codes::ability::MAGIC_IMMUNITY_CREEP).is_some()
    }

    pub fn is_invisible(&self, h: u32) -> bool {
        self.cloaked(h) || self.unit(h).is_some_and(|u| self.permanently_invisible(u))
    }

    /// Hidden by a buff that has finished fading in (Wind Walk, Invisibility).
    pub fn cloaked(&self, h: u32) -> bool {
        self.has_buff_flag(h, |b| b.invisible && b.fade <= 0.0)
    }

    pub fn is_ethereal(&self, h: u32) -> bool {
        // A buff (Banish), or the Ethereal ability itself (Aetl; measured: a footman
        // given it takes nothing from piercing attacks and 1.66 times from magic ones).
        self.has_buff_flag(h, |b| b.ethereal) || self.ability_with_code(h, codes::ability::ETHEREAL).is_some()
    }

    /// The factor on damage of an attack type to an ethereal unit: its entry in
    /// EtherealDamageBonus (NORMAL, PIERCE, SIEGE, MAGIC, CHAOS, SPELLS, HERO), applied
    /// to damage from an enemy, or from anyone under EtherealDamageBonusAlly
    /// (FUN_6f69b380).  1 for a unit that is not ethereal.
    pub fn ethereal_factor(&self, source: u32, target: u32, attack_type: &str) -> f32 {
        if !self.is_ethereal(target) {
            return 1.0;
        }
        const TYPES: [&str; 7] = ["normal", "pierce", "siege", "magic", "chaos", "spells", "hero"];
        let Some(i) = TYPES.iter().position(|t| t.eq_ignore_ascii_case(attack_type)) else { return 1.0 };
        let enemy = match (self.unit(source), self.unit(target)) {
            (Some(s), Some(t)) => !crate::natives::players::is_ally(self, t.owner, s.owner),
            _ => true,
        };
        if !enemy && self.misc_f32("EtherealDamageBonusAlly", 0.0) == 0.0 {
            return 1.0;
        }
        self.misc.get_list("Misc", "EtherealDamageBonus").get(i).and_then(|v| v.trim().parse().ok()).unwrap_or(1.0)
    }

    /// Damage wakes sleeping units.
    pub fn wake(&mut self, h: u32) {
        if let Some(u) = self.unit_mut(h) {
            u.buffs.retain(|b| !b.sleep && !b.ends_on_damage);
        }
        self.set_asleep(h, false);
    }

    /// Adds or refreshes a buff of the same type from the same ability.
    pub fn apply_buff(&mut self, target: u32, b: Buff) {
        self.apply_buff_tagged(target, b, true);
    }

    /// As `apply_buff`; a new buff takes the original's tags when `tagged` (its own and,
    /// with target art, its effect's: traced as the auras' first scan reaches others;
    /// an aura's bearer took its own as it was made).
    pub fn apply_buff_tagged(&mut self, target: u32, mut b: Buff, tagged: bool) {
        if self.unit(target).is_none_or(|u| u.dead) {
            return;
        }
        // An effect without a buff type (a fountain's) is told apart by its ability; a
        // stacking poison's stack info by its caster.
        let per_caster = crate::passives::STACKING_POISONS.iter().any(|p| p.1 == &b.id);
        // (Its timer's end from now: a missile's landing, or the tick's end.)
        let ends = (b.remaining.is_finite() && b.remaining < 1.0e6 && b.aura_left.is_none()).then_some(b.remaining);
        let clock = self.landing_clock.unwrap_or_else(|| self.bullet_clock(self.time_exact));
        let u = self.unit_mut(target).unwrap();
        if let Some(existing) = u.buffs.iter_mut().find(|x| x.id == b.id && (b.id != [0; 4] || x.ability == b.ability) && (!per_caster || x.caster == b.caster)) {
            if let Some(r) = ends.filter(|&r| r >= existing.remaining) {
                existing.ends_at = Some(clock + r as f64);
            }
            existing.remaining = existing.remaining.max(b.remaining);
            if b.aura_left.is_some() {
                existing.aura_left = b.aura_left;
            }
            existing.level = b.level;
            return;
        }
        // Its art's image (`+EIm`) is the engine's private object, outside the tags the
        // game's objects share (measured: its allocation names the second table).
        if tagged && b.id != [0; 4] {
            let slot = self.tags.take(&b.id);
            b.slot = slot;
            b.birth = self.tags.live.get(&slot).map_or(0, |e| e.1);
            b.ends_at = ends.map(|r| clock + r as f64);
            // (Its timer's start, CBuff vf211; read: the aura scans' buffs at 0.5
            // seconds on the quiet test map.)
            let n = self.tags.start_timer("532b50");
            // (Its time provisional: the tick's; an aura's span its scan's, another's
            // its own.)
            let span = if b.aura_left.is_none() && b.remaining.is_finite() && b.remaining < 1.0e6 { b.remaining } else { AURA_BUFF_TIME };
            self.tags.timer_objects.entry(slot).or_default().push((n, "532b50".into(), f32::from_bits(self.tags.clock), span));
            if matches!(self.ability_code_str(b.ability), codes::ability::PRIESTESS_TRUESHOT_AURA | codes::ability::COMMAND_AURA | codes::ability::AURA_WAR_DRUMS) {
                let owner = self.unit(target).map_or(0, |u| u.owner);
                self.tags.tech_buffs.push((slot, owner));
            }
            // Unholy Aura's buff makes a timer as it starts (`FUN_6f4bb8c0`,
            // `FUN_6f41def0`; read: each of Forestwalk's at 0.5 seconds).
            if &b.id == codes::buff::id::UNHOLY_AURA {
                let m = self.tags.take(codes::class::CONTINUOUS_MODIFIER);
                self.tags.buff_modifiers.insert(slot, m);
            }
        }
        // One that shows its bearer to its caster's owner (CBuffSharedVision's family,
        // vf213 `FUN_6f5304c0`) makes the bearer's shared vision the first time, after
        // its own (`FUN_6f688ba0`; read: Ensnare's on the creeps test map's dragons,
        // which the original crashed letting go without).
        if SHOWS_BEARER.contains(&&b.id) {
            b.vision_player = self.unit(b.caster).map(|c| c.owner);
            let made = self.unit(target).and_then(|u| u.extra.vision_record).is_some_and(|(s, born)| self.tags.live.get(&s).is_some_and(|e| e.1 == born));
            if tagged && !made {
                let s = self.tags.take(codes::class::SHARED_VISION);
                let born = self.tags.live.get(&s).map_or(0, |e| e.1);
                if let Some(u) = self.unit_mut(target) {
                    u.extra.vision_record = Some((s, born));
                }
            }
        }
        // Buff art attaches to the target (the buff's Targetart and Targetattach; read
        // only for a new buff, auras renewing theirs every scan).
        let art = self.objects.buffs.get(b.id).map(|o| (o.list("Targetart").first().cloned().unwrap_or_default(), o.list("Targetattach").first().cloned().unwrap_or_default()));
        if let Some((model, attach)) = art {
            if !model.is_empty() {
                let e = self.handles.insert_unseen(Obj::Effect(Effect { model, x: 0.0, y: 0.0, z: 0.0, target: Some((target, attach)), destroyed: false, facing: 0.0 }));
                b.effect = e;
            }
        }
        self.unit_mut(target).unwrap().buffs.push(b);
    }

    pub(crate) fn remove_buff_effect(&mut self, e: u32) {
        if e != 0 {
            if let Some(Obj::Effect(x)) = self.handles.get_mut(e) {
                x.destroyed = true;
            }
            self.dying_effects.push((e, self.time));
        }
    }

    /// Ages buffs, applies damage and healing over time, and refreshes auras.
    pub fn update_buffs(&mut self, vm: &mut Vm, dt: f32) {
        let units = self.unit_order.clone();
        let mut expired_effects = Vec::new();
        let mut ended_slots: Vec<(u32, u32, Option<f64>)> = Vec::new();
        let mut dots = Vec::new();
        let mut conversions = Vec::new();
        let mut released: Vec<(u32, u32, Id, bool)> = Vec::new();
        let mut stacks_ended: Vec<(u32, Id, Id, u32)> = Vec::new();
        let ethereal_heal = self.misc_f32("EtherealHealBonus", 1.66);
        for &h in &units {
            let heal_factor = if self.is_ethereal(h) { ethereal_heal } else { 1.0 };
            let Some(u) = self.unit_mut(h) else { continue };
            if u.dead {
                for b in u.buffs.drain(..) {
                    expired_effects.push(b.effect);
                }
                continue;
            }
            // A paused unit's buffs hold: they neither run out nor act (measured: a
            // paused footman under Rain of Fire keeps its burn buffs and loses no life).
            if u.paused {
                continue;
            }
            for b in &mut u.buffs {
                b.remaining -= dt;
                b.fade -= dt;
                if let Some(l) = b.aura_left.as_mut() {
                    *l -= dt;
                }
                // Strikes once a second end with the buff: none falls as it runs out
                // (measured: Breath of Fire's 5 seconds burn 5 times, the first at once).
                if b.dps != 0.0 && b.dps_every > 0.0 {
                    if b.remaining > 0.0 {
                        b.dps_next -= dt;
                        while b.dps_next <= 0.0 {
                            let f = if b.dps < 0.0 && b.ethereal_heal { heal_factor } else { 1.0 };
                            dots.push((b.caster, h, b.dps * b.dps_every * f));
                            b.dps_next += b.dps_every;
                        }
                    }
                } else if b.dps != 0.0 {
                    dots.push((b.caster, h, b.dps * dt));
                }
                u.mana = (u.mana + (b.mana_regen + b.mana_regen_pct * u.max_mana) * dt).min(u.max_mana);
                let f = if b.ethereal_heal { heal_factor } else { 1.0 };
                u.life = (u.life + (b.life_regen * f + b.life_regen_pct * u.max_life) * dt).min(u.max_life);
            }
            let mut lost_life = 0.0;
            let ended: Vec<(u32, Id, u32, bool)> = u.buffs.iter().filter(|b| b.remaining <= 0.0).map(|b| (b.caster, b.ability, b.level, b.stun)).collect();
            for (caster, a, lvl, stun) in ended {
                conversions.push((h, caster, a, lvl));
                released.push((h, caster, a, stun));
            }
            for b in u.buffs.iter().filter(|b| b.remaining <= 0.0 && crate::passives::STACKING_POISONS.iter().any(|p| p.1 == &b.id)) {
                stacks_ended.push((h, b.id, b.ability, b.level));
            }
            // (Its object goes with it, the newest first: read, Mafarazzo TD's fort
            // runner's Slow Poison `Bssd` and `Bssi` as they ran out, provisional for
            // the rest.)
            for b in u.buffs.iter().rev().filter(|b| b.remaining <= 0.0 && b.slot != 0) {
                ended_slots.push((b.slot, b.birth, b.ends_at));
            }
            u.buffs.retain(|b| {
                if b.remaining <= 0.0 {
                    expired_effects.push(b.effect);
                    lost_life += b.life_bonus;
                    false
                } else {
                    true
                }
            });
            if lost_life > 0.0 {
                u.max_life -= lost_life;
                u.life = u.life.min(u.max_life).max(1.0);
            }
            for c in u.cooldowns.values_mut() {
                *c = (*c - dt).max(0.0);
            }
            if let Some(t) = u.timed_life.as_mut().filter(|_| !u.extra.timed_life_paused) {
                *t -= dt;
            }
        }
        for e in expired_effects {
            self.remove_buff_effect(e);
        }
        // (Destroyed as its timer falls due, in that tick, before what fell due with it
        // started later: the fort runner's buffs, renewed by a missile's landing, before
        // that missile's objects, its death timer started after; read, the Plague
        // Tower's missiles destroyed in the main tick of their landing's clock and 5 on,
        // `FUN_6f6d4e30` from the agent queue, so its trace agrees to its end.)
        // (Put ahead of their equals the last first, so they go in order.)
        let mut ahead: Vec<(f64, u32)> = Vec::new();
        for (slot, birth, ends) in ended_slots {
            if self.tags.live.get(&slot).is_some_and(|e| e.1 == birth) {
                let m = self.tags.buff_modifiers.get(&slot).copied().filter(|m| self.tags.live.contains_key(m));
                for s in m.into_iter().chain([slot]) {
                    match ends {
                        Some(e) => ahead.push((e, s)),
                        None => self.tags.doom(s),
                    }
                }
            }
        }
        for (due, s) in ahead.into_iter().rev() {
            self.tags.doom_at_first(due, s);
        }
        // A stacking poison's stack info running out takes its part from the shared
        // strike, the last the strike itself (`World::poison_stacks`).
        for (h, info, a, lvl) in stacks_ended {
            let dot = self.poison_dot(a, lvl, &info);
            self.poison_stacks(h, &info, dot);
        }
        // Dark Conversion runs its course (CBuffDarkConversion vf41): the sleeper becomes
        // UnitID for the caster's player, the caster raising the summon events
        // (FUN_6f67b0b0).
        // Soul Preservation's end (CBuffSoulPreservation vf41): the held unit becomes the
        // caster's player's, the caster raising the summon events.
        for (h, caster, a, lvl) in conversions {
            let code = self.ability_code(a);
            if !matches!(code.as_str(), codes::ability::MALGANIS_DARK_CONVERSION | codes::ability::MALGANIS_SOUL_PRESERVATION) || self.unit(h).is_none_or(|u| u.dead) {
                continue;
            }
            let Some(owner) = self.unit(caster).map(|c| c.owner) else { continue };
            if code == codes::ability::MALGANIS_DARK_CONVERSION {
                let to = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("UnitID", lvl)).unwrap_or_default().trim());
                self.change_type(h, to);
            }
            if let Some(u) = self.unit_mut(h) {
                u.owner = owner;
                u.action = Action::Idle;
            }
            use crate::event_ids::*;
            self.queue_unit_event(h, EVENT_PLAYER_UNIT_SUMMON, EVENT_UNIT_SUMMON, EventCtx { other_unit: caster, ..Default::default() });
        }
        // A stun or Entangling Roots running out touches the unit with a hit of nothing
        // (measured: a footman stunned by Storm Bolt for 5 seconds shows a damage event of
        // 0 at their end, one rooted for 9 at theirs; one ensnared none).
        for (h, caster, a, stun) in released {
            if (stun || self.ability_code_str(a) == codes::ability::KEEPER_ENTANGLING_ROOTS) && self.unit(h).is_some_and(|u| !u.dead) {
                self.spell_damage(vm, caster, h, 0.0);
            }
        }
        for (src, h, amount) in dots {
            if amount >= 0.0 {
                self.spell_damage(vm, src, h, amount);
            } else if let Some(u) = self.unit_mut(h) {
                u.life = (u.life - amount).min(u.max_life);
            }
        }
        // Summons whose timed life ran out die.
        let expired: Vec<u32> = units.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && u.timed_life.is_some_and(|t| t <= 0.0))).collect();
        for h in expired {
            crate::natives::units::kill_unit(self, vm, h, 0);
        }
        self.update_auras(dt);
    }

    /// A flyer's burrow detection (`Abdt`, CAbilityBurrowDetector): its in-range object
    /// looks every half second from its making (read: Forestwalk's dragons and whelps at
    /// 0.5 seconds), each unit come within its Rng but itself counted for its owner
    /// (`FUN_6f407060`, `FUN_6f688990`), the unit's record (`Cdet`) made as the first
    /// finds it (read: the 18 of three dragons and fifteen whelps each finding the
    /// others of its camp).
    /// Returns the detectors looking now, each with the birth of its in-range object
    /// (the queue's order, `update_auras`) and how long before the turn's start its look
    /// fell due, in milliseconds.  With the turn's `reach` (the main clock its agent
    /// queue is brought to) and its end in milliseconds, a look whose due (as a turn of
    /// 100 ms crossing its half second would have it) is within reach is taken now, a
    /// turn ahead of its half second: as the turns run 25 ms off the tenths after a
    /// network game's save (`world::SaveWait`), the look due 55.0 falls among the turn's
    /// last ticks (read: Mafarazzo TD's LAN game saved at 53.8 seconds, the flying
    /// peasants' two detections at 55.0 before the keepalive of the turn ending 55.025).
    pub(crate) fn detection_looks(&mut self, dt: f32, reach: Option<(f64, f64)>) -> Vec<(u32, u32, f32)> {
        let detectors: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.extra.sleeping && u.extra.flyer_pil.is_some())).collect();
        let mut looks = Vec::new();
        for h in detectors {
            let Some(u) = self.unit_mut(h) else { continue };
            // (Its clock starts at its first look, as an aura's.)
            let Some(prev) = u.extra.detect_clock else {
                u.extra.detect_clock = Some(0.0);
                continue;
            };
            // (Counted in whole milliseconds: tenths of a second summed drift, a look a
            // turn late by 46 seconds where the original's fall on the half second, read
            // in Mafarazzo TD's LAN game at turn 461.)
            let dt_ms = (dt * 1000.0).round();
            let now = prev + dt_ms;
            u.extra.detect_clock = Some(now);
            let half = (now / 500.0).floor() * 500.0;
            let behind = if (now / 500.0).floor() > (prev / 500.0).floor() {
                // (Not again, when taken a turn ahead.)
                if u.extra.detect_ahead.take() == Some(half) {
                    continue;
                }
                now - half
            } else {
                let next = half + 500.0;
                let Some((reach, end)) = reach else { continue };
                let due = end - now as f64 + next as f64 - 100.0;
                if u.extra.detect_ahead == Some(next) || due / 1000.0 > reach {
                    continue;
                }
                u.extra.detect_ahead = Some(next);
                now - dt_ms - next + 100.0
            };
            let pil = u.extra.flyer_pil.unwrap_or(0);
            looks.push((h, self.tags.live.get(&pil).map_or(0, |e| e.1), behind));
        }
        looks
    }

    /// The detectors' looks due this turn, each to be taken among its movement steps as
    /// its timer falls due on the agent queue (`World::looks_before`): read, Mafarazzo
    /// TD's peasant's look due at 46.5 seconds, its three detections made after the
    /// first step (due 46.49865) and the objects of its tick's region trigger's order,
    /// before an old path freed in the second step (46.52865); the one due at 47.0, its
    /// detection before the paths freed in the first step (47.00863).  Provisional: only
    /// on a map with no aura bearers; where an aura's scans may share the queue the
    /// looks wait with them for the turn's end (`update_auras`, its buffs' regeneration
    /// and lapses counted from there).
    pub(crate) fn plan_detection_looks(&mut self, dt: f32) {
        self.looks_due = None;
        if self.unit_order.iter().any(|&h| self.aura_bearer(h)) {
            self.looks_carried.clear();
            return;
        }
        let start = self.game_ms.wrapping_sub((dt as f64 * 1000.0).round() as u32) as f64;
        let mut looks: Vec<(f64, u32, u32)> = std::mem::take(&mut self.looks_carried);
        let reach = self.tick_clocks.1.len().checked_sub(1).and_then(|i| self.tick_abs(i)).map(|r| (r, self.game_ms as f64));
        looks.extend(self.detection_looks(dt, reach).into_iter().map(|(h, birth, behind)| ((start - behind as f64) / 1000.0, birth, h)));
        looks.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        self.looks_due = Some(looks);
    }

    /// Takes the looks due by `until` (seconds since the game began, a main clock), or
    /// all those left, each walker carried on to the look's due, its queue's clock as it
    /// falls due (`FUN_6f161040`; read: Mafarazzo TD's creep closing on the
    /// second flying peasant at 206.8 a second, 901.47 off by the main clock of the
    /// look's tick, 57.496616, against 901, found by the look due 57.5 in the original's,
    /// in turn 576, the port's a look later).  The look is a request on the relation
    /// dispatch (an in-range listener's, NIpse::CPoPoInterfLis vf8 `FUN_6f15ef40`),
    /// whose clock reads its due as it runs (read: 57.500000 at each of its tests), and
    /// which runs after the agent queue's events in each main tick (`FUN_6f04c1a0`): so
    /// `until` is the main clock of the step's tick, the look before the step when due
    /// by it.
    pub(crate) fn looks_before(&mut self, until: Option<f64>) {
        let Some(due) = self.looks_due.as_mut() else { return };
        let n = due.iter().take_while(|l| until.is_none_or(|u| l.0 <= u)).count();
        let now: Vec<(f64, u32, u32)> = due.drain(..n).collect();
        for (at, _, h) in now {
            let clock = ((at - self.clock_wraps as f64 * 300.0) as f32).to_bits();
            self.detection_look(h, Some(clock));
        }
    }

    /// Whether a unit bears one of the auras `update_auras` scans for.
    fn aura_bearer(&self, h: u32) -> bool {
        self.aura_sources(h).iter().any(|(a, _)| matches!(self.ability_code_str(*a), codes::ability::PALADIN_DEVOTION_AURA | codes::ability::ARCH_MAGE_BRILLIANCE_AURA | codes::ability::DEATH_KNIGHT_UNHOLY_AURA | codes::ability::CHIEFTAIN_ENDURANCE_AURA | codes::ability::PRIESTESS_TRUESHOT_AURA | codes::ability::DREADLORD_VAMPIRIC_AURA | codes::ability::KEEPER_THORNS_AURA | codes::ability::AURA_REGENERATION_WARD | codes::ability::MANA_REGENERATION_AURA | codes::ability::AURA_WAR_DRUMS | codes::ability::COMMAND_AURA | codes::ability::AURA_SLOW))
    }

    /// One detector's look (`detection_looks`), the walkers taken where they are at the
    /// main clock `clock` when given.
    fn detection_look(&mut self, h: u32, clock: Option<u32>) {
        let Some(u) = self.unit(h) else { return };
        let (owner, x, y) = (u.owner, u.x, u.y);
        let range = self.ability_with_code(h, codes::ability::BURROW_DETECTION_FLYERS).map_or(900.0, |(a, l)| self.ability_real(a, "Rng", l).max(900.0));
        // (Within its range of the unit's collision circle: the in-range listener's test,
        // `FUN_6f15eac0`, the distance under the range plus the position's collision,
        // which must be above 0; read, Plunder Isle's red drake's first look finding a
        // gnoll 920.9 away, its collision 32, and not one 933.5 away.  The position's is
        // the type's held to at least 1, `DAT_6fd3c748`, from_int(1) by the initializer
        // at 0x6f001b80, `CUnit::vf91_6f6945a0`: read, Mafarazzo TD's creeps, of
        // collision 0, found as they come within 900 of Red's peasant.)
        // (Each walker where its velocity takes it by the look's due, `FUN_6f161040`:
        // read, the creeps found at 21.5 seconds, a turn before the port's places after
        // its steps would have them; `World::looks_before`.)
        self.script_clock = clock;
        // (Not one a script removed, gone with the moment: traced, the Sell trigger's
        // n001, found by no look in the maftw games.)
        let found: Vec<u32> = self.unit_order.iter().copied().filter(|&o| o != h && !self.pending_removals.contains(&o) && self.unit(o).is_some_and(|t| !t.dead && !t.extra.detected_by.iter().any(|d| d.0 == owner)) && self.place_now(o).zip(self.unit(o)).is_some_and(|((tx, ty), t)| (tx - x).hypot(ty - y) < range + t.collision.max(1.0))).collect();
        self.script_clock = None;
        // (Come in in the reverse of the order its search finds them, as an aura's,
        // `FUN_6f15f2a0`; one record a unit whoever's detectors find it, made by the
        // first, `FUN_6f688990` at the unit's +0x130.)
        let mut found = crate::natives::units::spatial_order(self, found);
        found.reverse();
        for o in found {
            log::trace!("{h} detects {o} ({:?})", self.unit(o).map(|t| (crate::objects::id_str(t.type_id), t.owner, t.x, t.y, t.hidden)));
            let s = match self.unit(o).and_then(|t| t.extra.detected_by.first()) {
                Some(&(_, s)) => s,
                None => self.tags.take(codes::class::DETECTION),
            };
            if let Some(t) = self.unit_mut(o) {
                t.extra.detected_by.push((owner, s));
            }
        }
    }

    /// Whether a toggled ability is on: Immolation while it burns, the others while
    /// their buff lasts.
    pub fn toggle_active(&self, h: u32, a: Id) -> bool {
        if self.ability_code_str(a) == codes::ability::DEMON_HUNTER_IMMOLATION {
            return self.ground_effects.iter().any(|e| e.caster == h && e.ability == a && e.elapsed < e.duration);
        }
        self.unit(h).is_some_and(|u| u.buffs.iter().any(|b| b.ability == a))
    }

    /// Whether a toggled ability that is on may be turned off now: all but Divine Shield,
    /// which only under CanDeactivateDivineShield (CAbilityDivineShield::vf198).
    pub fn toggle_can_end(&self, a: Id) -> bool {
        self.ability_code_str(a) != codes::ability::PALADIN_DIVINE_SHIELD || self.misc_f32("CanDeactivateDivineShield", 0.0) != 0.0
    }

    /// An off order (an ability's Unorder, Mana Shield's Orderoff) for a toggled ability
    /// that is on: ends it.
    pub fn toggle_off_order(&mut self, h: u32, name: &str) -> bool {
        let Some(u) = self.unit(h) else { return false };
        let found = u.abilities.iter().map(|&(a, _)| a).find(|&a| {
            let o = self.objects.abilities.get(a);
            match self.ability_code_str(a) {
                codes::ability::DEMON_HUNTER_IMMOLATION | codes::ability::PALADIN_DIVINE_SHIELD | codes::ability::MANA_FLARE | codes::ability::THORNY_SHIELD_CREEP | codes::ability::MAGIC_DEFENSE => o.is_some_and(|o| o.text("Unorder").eq_ignore_ascii_case(name)),
                codes::ability::SEA_WITCH_MANA_SHIELD => o.is_some_and(|o| o.text("Orderoff").eq_ignore_ascii_case(name)),
                _ => false,
            }
        });
        let Some(a) = found else { return false };
        if !self.toggle_active(h, a) || !self.toggle_can_end(a) {
            return true;
        }
        if self.ability_code_str(a) == codes::ability::DEMON_HUNTER_IMMOLATION {
            for e in self.ground_effects.iter_mut().filter(|e| e.caster == h && e.ability == a) {
                e.elapsed = e.duration;
            }
        }
        if let Some(u) = self.unit_mut(h) {
            u.buffs.retain(|b| b.ability != a);
            if u.channel.as_ref().is_some_and(|c| c.ability == a) {
                u.channel = None;
            }
        }
        true
    }

    /// Whether a unit's auras reach others, under MiscGame's rules: illusions, invisible
    /// units, polymorphed ones, burrowed ones, animated dead, and flying heroes bestow
    /// their auras only where IllusionsBestowAuras (and the rest) say so.
    fn bestows_auras(&self, h: u32) -> bool {
        let Some(u) = self.unit(h) else { return false };
        let allowed = |key: &str| self.misc_f32(key, 1.0) != 0.0;
        let polymorphed = u.buffs.iter().any(|b| matches!(self.ability_code_str(b.ability), codes::ability::POLYMORPH | codes::ability::SHADOW_HUNTER_HEX));
        let burrowed = u.abilities.iter().any(|&(a, l)| self.ability_code_str(a) == codes::ability::BURROW && self.objects.abilities.get(a).is_some_and(|o| crate::objects::id_from_str(o.level_str("UnitID", l.max(1) as u32).trim()) == u.type_id));
        let flying_hero = u.is_hero && self.move_kind(h) == crate::pathing::Move::Fly;
        !(u.extra.illusion.is_some() && !allowed("IllusionsBestowAuras")
            || self.is_invisible(h) && !allowed("InvisibleUnitsBestowAuras")
            || polymorphed && !allowed("PolymorphedUnitsBestowAuras")
            || burrowed && !allowed("BurrowedUnitsBestowAuras")
            || u.extra.animated && !allowed("AnimatedUnitsBestowAuras")
            || flying_hero && !allowed("FlyingHeroesBestowAuras"))
    }

    /// Auras give their buff to qualifying units in range, refreshed every update.
    /// Auras, as the original runs them (measured with Devotion Aura): each bearer
    /// scans every half second from when it began to bear one, the first scan half a
    /// second in, giving those in range its buff for 2 seconds; every 2 seconds it
    /// drops the buffs it gave whose 2 seconds have run out (a footman leaving at 6.13,
    /// 6.38, or 6.63 seconds loses the buff at 10.01).
    /// The aura buffs' timers started again as their bearers' auras sweep (CBuff vf211):
    /// at each due of the aura's periodic timer (`40b5e0`, every 2 seconds), at the first
    /// main tick whose clock reaches it, the bearers' own from the due, then the others'
    /// by their making from that tick's clock (read: the quiet test map's eight at 4
    /// seconds, counts 652 to 659, the bearers' due at 8.0, the others' at 8.004948, the
    /// clock of the tick after 4.0's).  Only the counts and times are kept here: the
    /// buffs lapse in `update_auras`.
    pub(crate) fn restart_aura_buff_timers(&mut self) {
        let clocks = self.tick_clocks.1.clone();
        if clocks.len() < 2 {
            return;
        }
        // This tick's main ticks: all but the one after it.
        let ticks = &clocks[..clocks.len() - 1];
        let last = ticks[ticks.len() - 1];
        let before = crate::efloat::sub(ticks[0], crate::motion::TICK);
        let half_wrap = f32::from_bits(crate::motion::WRAP) / 2.0;
        // Each sweep due in this tick: its main tick, the due, the bearer, the aura.
        let mut sweeps: Vec<(usize, u32, u32, String)> = Vec::new();
        let mut dues: Vec<(u32, u32)> = Vec::new();
        for &h in &self.unit_order {
            let Some(u) = self.unit(h).filter(|u| !u.dead) else { continue };
            for &(s, birth) in &u.extra.object_slots[2] {
                // (The aura's timer looked for first: most slots have none, and the live
                // objects' tree is the bigger lookup.)
                let Some(at) = self.tags.timer_objects.get(&s).and_then(|v| v.iter().find(|x| x.1 == "40b5e0")).map(|x| x.2) else { continue };
                let Some(code) = self.tags.live.get(&s).filter(|e| e.1 == birth).map(|e| e.0) else { continue };
                let period = 2.0f32.to_bits();
                let mut due = self.tags.aura_dues.get(&s).copied().unwrap_or_else(|| crate::efloat::add(at.to_bits(), period));
                // (Past the main clock's wrap, its due is set back with it.)
                if f32::from_bits(due) - f32::from_bits(last) > half_wrap {
                    due = crate::efloat::sub(due, crate::motion::WRAP);
                }
                while f32::from_bits(due) <= f32::from_bits(before) {
                    due = crate::efloat::add(due, period);
                }
                while f32::from_bits(due) <= f32::from_bits(last) {
                    let k = ticks.iter().position(|&c| f32::from_bits(c) >= f32::from_bits(due)).unwrap_or(0);
                    sweeps.push((k, due, h, String::from_utf8_lossy(&code).to_string()));
                    due = crate::efloat::add(due, period);
                }
                dues.push((s, due));
            }
        }
        self.tags.aura_dues.extend(dues);
        if sweeps.is_empty() {
            return;
        }
        // The buffs each keeps: by its tick, the bearers' own first, by their making.
        let mut kept: Vec<(usize, bool, u32, u32, u32)> = Vec::new();
        for &t in &self.unit_order {
            let Some(u) = self.unit(t) else { continue };
            for b in u.buffs.iter().filter(|b| b.id != [0; 4] && b.aura_left.is_some_and(|l| l >= 0.0)) {
                let code = self.ability_code(b.ability);
                let Some(&(k, due, _, _)) = sweeps.iter().find(|x| x.2 == b.caster && x.3 == code) else { continue };
                let slot = if b.slot != 0 { Some(b.slot) } else { u.extra.object_slots[2].iter().find(|s| self.tags.live.get(&s.0).is_some_and(|e| e.0 == b.id && e.1 == s.1)).map(|s| s.0) };
                let Some(slot) = slot else { continue };
                let birth = self.tags.live.get(&slot).map_or(0, |e| e.1);
                let other = t != b.caster;
                let at = if other { clocks[k] } else { due };
                kept.push((k, other, birth, slot, at));
            }
        }
        kept.sort_by_key(|x| (x.0, x.1, x.2));
        for (_, _, _, slot, at) in kept {
            let n = self.tags.start_timer("532b50");
            let v = self.tags.timer_objects.entry(slot).or_default();
            v.retain(|x| x.1 != "532b50");
            v.push((n, "532b50".into(), f32::from_bits(at), AURA_BUFF_TIME));
        }
    }

    pub(crate) fn update_auras(&mut self, dt: f32) {
        let mut sweeps = Vec::new();
        let bearers: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.aura_bearer(h)).collect();
        let mut scanning = crate::collections::HashSet::default();
        // A new bearer has its own aura at once (measured: an Archmage that learns
        // Brilliance Aura regains its 0.75 a second from then, 17.00 mana in 10 seconds
        // with its 0.95 by intelligence; those near it from the first scan, 13.79 for a
        // Sorceress).
        let mut fresh = crate::collections::HashSet::default();
        // The scans due this tick (`plan_aura_scans`): those planned for its end now.
        let plan = std::mem::take(&mut self.aura_plan);
        let n = self.step_clocks.len();
        let dt_ms = (dt as f64 * 1000.0).round() as u32;
        for h in bearers {
            let u = self.unit_mut(h).unwrap();
            let prev = u.extra.aura_clock;
            let now = prev.map_or(0.0, |c| c + dt);
            u.extra.aura_clock = Some(now);
            u.extra.aura_ms = Some(match (u.extra.aura_ms, prev) {
                (Some((first, ms)), _) => (first, ms + dt_ms),
                (None, Some(c)) => (100, (c * 1000.0).round() as u32 + dt_ms),
                (None, None) => (dt_ms, 0),
            });
            let Some(prev) = prev else {
                fresh.insert(h);
                continue;
            };
            let half = (now / 0.5).floor();
            if half > (prev / 0.5).floor() && u.extra.aura_ahead == Some(half as u32) {
                u.extra.aura_ahead = None;
            }
            if plan.iter().any(|p| p.0 == h && p.2 >= n) {
                scanning.insert(h);
            }
            if (now / 2.0).floor() > (prev / 2.0).floor() {
                sweeps.push(h);
            }
        }
        // The detectors' looks share the scans' queue (`aura_grants`): the tick's not yet
        // taken with its scans (`plan_aura_scans`).
        self.looks_due = None;
        let looks = self.aura_looks.take().unwrap_or_default();
        self.aura_grants(&scanning, &fresh, looks);
        self.aura_lapses(&sweeps);
    }

    /// Plans this tick's aura scans: each bearer's at the half seconds of its clock (from
    /// the start of the tick it began to bear one in), in the tick whose end is past its
    /// due, a tick ahead of its clock's crossing when the turns run off the tenths;
    /// before the first step of the tick due after it, as the original's in-range
    /// listener's check runs at its due among the agent queue's events (read: the
    /// original's replays of games played alone, turns of 75 to 125 ms, whose first
    /// scan's six buffs at 0.5 seconds come before the frees of the step due 0.54, in a
    /// tick from 500 to 600 ms too).  The detectors' looks there share the scans' queue
    /// (`aura_grants`): this tick's go with its first scans, else at its end.
    pub(crate) fn plan_aura_scans(&mut self, dt: f32) {
        self.aura_plan.clear();
        self.aura_looks = None;
        if self.looks_due.is_none() && self.unit_order.iter().any(|&h| self.aura_bearer(h)) {
            self.aura_looks = Some(self.detection_looks(dt, None).into_iter().map(|(h, k, _)| (k, h)).collect());
        }
        let n = self.step_clocks.len();
        let end = self.game_ms as i64;
        let dt_ms = (dt as f64 * 1000.0).round() as i64;
        let bearers: Vec<u32> = self.unit_order.iter().copied().filter(|&h| self.aura_bearer(h)).collect();
        for h in bearers {
            let Some(u) = self.unit(h) else { continue };
            let Some(prev) = u.extra.aura_clock else { continue };
            let (first, ms) = u.extra.aura_ms.unwrap_or((100, (prev * 1000.0).round() as u32));
            let now = prev + dt;
            let now_ms = ms as i64 + dt_ms;
            let half = (now / 0.5).floor() as u32;
            let due = |k: u32| end - now_ms + k as i64 * 500 - first as i64;
            let (k_half, ahead) = if half > (prev / 0.5).floor() as u32 {
                if u.extra.aura_ahead == Some(half) {
                    continue;
                }
                (half, false)
            } else if u.extra.aura_ahead != Some(half + 1) && due(half + 1) < end {
                (half + 1, true)
            } else {
                continue;
            };
            let at = due(k_half);
            let k = (0..n).find(|&k| self.step_ticks.get(k).is_some_and(|&t| t * 5 >= at)).unwrap_or(n);
            self.aura_plan.push((h, k_half, k));
            if ahead {
                if let Some(u) = self.unit_mut(h) {
                    u.extra.aura_ahead = Some(k_half);
                }
            }
        }
    }

    /// The aura scans planned before step `k` (`plan_aura_scans`), with the tick's looks.
    pub(crate) fn aura_scans_before(&mut self, k: usize) {
        let now: crate::collections::HashSet<u32> = self.aura_plan.iter().filter(|p| p.2 == k).map(|p| p.0).collect();
        if now.is_empty() {
            return;
        }
        self.aura_plan.retain(|p| p.2 != k);
        let looks = self.aura_looks.take().unwrap_or_default();
        self.aura_grants(&now, &Default::default(), looks);
    }

    /// The auras of the bearers scanning (and of the fresh, on themselves alone) given to
    /// those in range, with the detectors' `looks` (each with its in-range object's birth).
    fn aura_grants(&mut self, scanning: &crate::collections::HashSet<u32>, fresh: &crate::collections::HashSet<u32>, looks: Vec<(u32, u32)>) {
        let mut grants = Vec::new();
        for &h in &self.unit_order {
            let Some(u) = self.unit(h) else { continue };
            if u.dead {
                continue;
            }
            // (Only a unit with an aura is asked whether it bestows them: asking every unit
            // each scan was most of a step on a map of many units, as MiniRPG's.)
            // Nor one not scanning now: only Engineering Upgrade, its bearer's own, grants
            // outside a scan.
            let listed = scanning.contains(&h) || fresh.contains(&h);
            if !listed && !self.aura_sources(h).iter().any(|&(a, _)| self.ability_code_str(a) == codes::ability::TINKERER_ENGINEERING_UPGRADE) {
                continue;
            }
            let auras: Vec<(Id, i32)> = self
                .aura_sources(h)
                .into_iter()
                .filter(|&(a, _)| {
                    let code = self.ability_code_str(a);
                    AURA_CODES.contains(&code) && (listed || code == codes::ability::TINKERER_ENGINEERING_UPGRADE)
                })
                .collect();
            if auras.is_empty() {
                continue;
            }
            let bestows = self.bestows_auras(h);
            for (a, lvl) in auras {
                let code = self.ability_code(a);
                let lvl = lvl.max(1) as u32;
                let buff = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default();
                let mut id = id_from_str(buff.trim());
                // An aura naming no buff gives its class's own, its code with B for A (a
                // fountain's ACnr, an Aoar with none, gives Boar: the Healing Ward icon in
                // the status bar and ANrmTarget on the unit).
                if id == [0; 4] && code.len() == 4 && code.starts_with('A') {
                    let own = id_from_str(&format!("B{}", &code[1..]));
                    if self.objects.buffs.get(own).is_some() {
                        id = own;
                    }
                }
                let mut b = Buff { id, ability: a, level: lvl, caster: h, remaining: 0.5, ..Default::default() };
                match code.as_str() {
                    // Devotion Aura: armor bonus (DataA).
                    codes::ability::PALADIN_DEVOTION_AURA => b.armor = self.data(a, "DataA", lvl),
                    // Brilliance Aura: mana regeneration (DataA).
                    codes::ability::ARCH_MAGE_BRILLIANCE_AURA => b.mana_regen = self.data(a, "DataA", lvl),
                    // Unholy Aura: movement speed factor (DataA) and life regeneration (DataB).
                    codes::ability::DEATH_KNIGHT_UNHOLY_AURA => {
                        b.move_factor = self.data(a, "DataA", lvl);
                        b.life_regen = self.data(a, "DataB", lvl);
                    }
                    // Endurance Aura: movement (DataA) and attack speed (DataB) factors.
                    codes::ability::CHIEFTAIN_ENDURANCE_AURA => {
                        b.move_factor = self.data(a, "DataA", lvl);
                        b.attack_factor = self.data(a, "DataB", lvl);
                    }
                    // Trueshot Aura: damage bonus factor (DataA).
                    codes::ability::PRIESTESS_TRUESHOT_AURA => b.damage_factor = self.data(a, "DataA", lvl),
                    // Vampiric Aura: a share of attack damage returns as life (DataA).
                    codes::ability::DREADLORD_VAMPIRIC_AURA => b.life_steal = self.data(a, "DataA", lvl),
                    // Thorns Aura: melee attackers take damage (DataA, a fraction when DataB).
                    codes::ability::KEEPER_THORNS_AURA => {
                        b.return_damage = self.data(a, "DataA", lvl);
                        b.return_pct = self.data(a, "DataB", lvl) != 0.0;
                    }
                    // Regeneration (a healing ward): DataA life a second, of maximum life
                    // when DataB.
                    codes::ability::AURA_REGENERATION_WARD => {
                        if self.data(a, "DataB", lvl) != 0.0 {
                            b.life_regen_pct = self.data(a, "DataA", lvl);
                        } else {
                            b.life_regen = self.data(a, "DataA", lvl);
                        }
                    }
                    // Neutral Regen (mana only, a fountain of mana): DataA mana a second, of
                    // maximum mana when DataB.
                    codes::ability::MANA_REGENERATION_AURA => {
                        if self.data(a, "DataB", lvl) != 0.0 {
                            b.mana_regen_pct = self.data(a, "DataA", lvl);
                        } else {
                            b.mana_regen = self.data(a, "DataA", lvl);
                        }
                    }
                    // Engineering Upgrade: its bearer moves DataA faster and deals DataB
                    // more damage (BNeg, on itself only).
                    codes::ability::TINKERER_ENGINEERING_UPGRADE => {
                        b.move_factor = self.data(a, "DataA", lvl);
                        b.damage_bonus = self.data(a, "DataB", lvl);
                    }
                    // War Drums and Command Aura: attack damage increase (DataA).
                    codes::ability::AURA_WAR_DRUMS | codes::ability::COMMAND_AURA => b.damage_factor = self.data(a, "DataA", lvl) + self.upgrade_ability_bonus(u.owner, u.type_id, codes::upgrade::AURA_DATA_AN_ABILITYS_DATAA, &code),
                    // Slow Aura (a tornado): enemies move (DataA) and attack (DataB) slower.
                    codes::ability::AURA_SLOW => {
                        b.move_factor = self.data(a, "DataA", lvl);
                        b.attack_factor = self.data(a, "DataB", lvl);
                    }
                    _ => continue,
                }
                // Engineering Upgrade is its bearer's own; the rest are auras.
                if code != codes::ability::TINKERER_ENGINEERING_UPGRADE && !bestows {
                    continue;
                }
                let area = if code == codes::ability::TINKERER_ENGINEERING_UPGRADE { 0.0 } else { self.data(a, "Area", lvl) };
                // Whom it reaches: enemies (a slow aura), allies, or, for a regeneration
                // whose targets name no side (a fountain), everyone.
                let targs = self.objects.abilities.get(a).map(|o| o.level_str("targs", lvl).to_ascii_lowercase()).unwrap_or_default();
                let sided = ["friend", "allies", "player", "enemy", "neutral"].iter().any(|s| targs.split(',').any(|t| t.trim() == *s));
                let reach = if code == codes::ability::AURA_SLOW {
                    Some(true)
                } else if matches!(code.as_str(), codes::ability::AURA_REGENERATION_WARD | codes::ability::MANA_REGENERATION_AURA) && !sided {
                    None
                } else {
                    Some(false)
                };
                let mut area = area;
                if code != codes::ability::TINKERER_ENGINEERING_UPGRADE {
                    if fresh.contains(&h) {
                        area = 0.0;
                    } else if !scanning.contains(&h) {
                        continue;
                    }
                    b.remaining = f32::INFINITY;
                    b.aura_left = Some(2.0);
                }
                grants.push((h, u.owner, u.x, u.y, area, b, reach, crate::objects::id_from_str(&code)));
            }
        }
        // The auras' scans and the detectors' looks fall due together, in the order
        // their timers were made: a bearer's as it was, a detector's with its in-range
        // object (read: Forestwalk's half-second objects, a Hellcaller's Unholy Aura
        // buffs, a dragon's detections, more buffs, two dragons', then the whelps',
        // theirs made as they woke at dawn).
        enum Due {
            Grant(u32, u8, f32, f32, f32, Box<Buff>, Option<bool>, crate::objects::Id),
            Look(u32),
        }
        let mut due: Vec<(u32, Due)> = grants
            .into_iter()
            .map(|(src, owner, x, y, area, b, reach, code)| (self.unit(src).map_or(0, |u| u.extra.oid.1), Due::Grant(src, owner, x, y, area, Box::new(b), reach, code)))
            .collect();
        due.extend(looks.into_iter().map(|(k, h)| (k, Due::Look(h))));
        due.sort_by_key(|d| d.0);
        for (_, d) in due {
            let (src, owner, x, y, area, b, reach, code) = match d {
                Due::Look(h) => {
                    self.detection_look(h, None);
                    continue;
                }
                Due::Grant(src, owner, x, y, area, b, reach, code) => (src, owner, x, y, area, *b, reach, code),
            };
            // Neutral Passive's units are neither friend nor enemy to another's aura
            // unless it names them (`neutral`; read: a Neutral Hostile Hellcaller's
            // Unholy Aura, `friend`, leaving Forestwalk's deer that walk by).
            let neutral_out = !self.objects.abilities.get(b.ability).is_some_and(|o| o.level_str("targs", b.level).to_ascii_lowercase().split(',').any(|t| t.trim() == "neutral"));
            // A Healing Ward's regeneration (Aoar) takes the hurt alone (measured: Boar
            // on grunts short of their life beside the ward, none on a Shaman, a Raider,
            // or a Spirit Walker at their full); a fountain's, naming no side
            // (`reach` None), everyone about it, as the melee starts' traced objects have
            // it.
            let hurt_only = code == *codes::ability::id::AURA_REGENERATION_WARD && reach.is_some();
            let targets: Vec<u32> = self
                .unit_order
                .iter()
                .copied()
                .filter(|&t| {
                    // Without an area (Engineering Upgrade) only the bearer; within it of
                    // the unit's collision circle (read: Plunder Isle's Command Aura on a
                    // red drake 936.6 away, its collision 48).
                    (area > 0.0 || t == src) && self.unit(t).is_some_and(|u| !u.dead && !u.is_building && (u.x - x).hypot(u.y - y) <= area + if area > 0.0 { u.collision } else { 0.0 } && reach.is_none_or(|enemies| crate::natives::players::is_ally(self, owner, u.owner) != enemies && !(neutral_out && u.owner == crate::types::PLAYER_NEUTRAL_PASSIVE && owner != u.owner)) && self.aura_serves(&code, u.type_id) && !(hurt_only && u.life >= u.max_life))
                })
                .collect();
            // (Laid in the reverse of the order a search of the map finds them,
            // `spatial_order`: read, which unit took each of the quiet test map's aura
            // buffs at 2 seconds, the trolls' and the ogres'.)
            let mut targets = crate::natives::units::spatial_order(self, targets);
            targets.reverse();
            for t in targets {
                self.apply_buff_tagged(t, b.clone(), t != src || area > 0.0 && false);
            }
        }
    }

    /// The sweeps, and the buffs of bearers that are gone once lapsed.  (The buffs a
    /// sweep keeps start their timers again in `restart_aura_buff_timers`.)
    fn aura_lapses(&mut self, sweeps: &[u32]) {
        let lapsed: Vec<(u32, u32)> = self
            .unit_order
            .iter()
            .flat_map(|&t| self.unit(t).into_iter().flat_map(move |u| u.buffs.iter().map(move |b| (t, b))))
            .filter(|(_, b)| b.aura_left.is_some_and(|l| l < 0.0) && (sweeps.contains(&b.caster) || self.unit(b.caster).is_none()))
            .map(|(t, b)| (t, b.effect))
            .collect();
        for (t, effect) in lapsed {
            if let Some(u) = self.unit_mut(t) {
                u.buffs.retain(|b| !(b.effect == effect && b.aura_left.is_some_and(|l| l < 0.0)));
            }
            if effect != 0 {
                self.remove_buff_effect(effect);
            }
        }
    }

    /// A unit's abilities and those of the items it carries, at their first level: an
    /// item's aura is its bearer's (measured: OrcX03a's Rexxar holds BHad, BHab, and
    /// BOac in the original, from the Devotion, Brilliance, and Command Aura of the
    /// heroes' blba, mnsf, and shhn; ours gave none).
    fn aura_sources(&self, h: u32) -> Vec<(Id, i32)> {
        let Some(u) = self.unit(h) else { return Vec::new() };
        // (Most units carry nothing: no items' abilities to look up.)
        if u.inventory.iter().all(|&i| i == 0) {
            return u.abilities.clone();
        }
        let items = u.inventory.iter().filter_map(|&i| self.item(i)).flat_map(|i| self.item_abilities(i.type_id)).map(|a| (a, 1));
        u.abilities.iter().copied().chain(items).collect()
    }

    /// Spell damage: the DamageBonusSpells table applies, armor value does not.
    pub fn spell_damage(&mut self, vm: &mut Vm, source: u32, target: u32, amount: f32) {
        let Some(t) = self.unit(target) else { return };
        if t.dead || self.unit_invulnerable(t) || self.buff_mods(target).5 {
            return;
        }
        // Magic immune units ignore spell damage (MagicImmunesResistDamage).
        if self.is_magic_immune(target) && self.misc_f32("MagicImmunesResistDamage", 1.0) != 0.0 {
            return;
        }
        let def_type = self.defense_type(t);
        let col = crate::upgrades::DEFENSE_TYPES.iter().position(|c| *c == def_type).unwrap_or(7);
        let mult: f32 = self.misc.get_list("Misc", "DamageBonusSpells").get(col).and_then(|v| v.trim().parse().ok()).unwrap_or(1.0);
        let ethereal = self.ethereal_factor(source, target, "spells");
        let reduction = self.unit(target).map_or(0.0, |u| u.item_bonus.spell_reduction).clamp(0.0, 1.0);
        let dmg = self.illusion_damage(source, target, self.elunes_grace(target, "spells", amount * mult * ethereal)) * (1.0 - reduction);
        let owner = t.owner;
        // A spell shows its caster to the target's owner (FUN_6f67fde0).
        self.reveal_attacker(source, target, 0.0);
        self.wake(target);
        let linked_dead = self.take_life(target, dmg);
        let dead = self.unit(target).is_some_and(|t| t.life <= 0.405);
        if !dead {
            self.phase_shift(target);
        }
        for d in linked_dead {
            crate::natives::units::kill_unit(self, vm, d, source);
        }
        let ctx = EventCtx { unit: target, other_unit: source, damage: dmg, event_id: EVENT_UNIT_DAMAGED, player: owner, has_player: true, ..Default::default() };
        self.fire(vm, ctx, |_, k| matches!(k, EventKind::Unit { unit, event } if *unit == target && *event == EVENT_UNIT_DAMAGED));
        // (A touch of nothing, a poison's or a frost attack's before its damage, hurts
        // for no damage: CAbilityMove's damage hook, `FUN_6f5fa400`, runs from none;
        // read: Mafarazzo TD's fort runner, struck by a Slow Poison missile, its buffs
        // made before its walk away.)
        if !dead && source != target && dmg > 0.0 {
            if !self.ai_flees(target, source) {
                self.retaliate(target, source, true);
            }
        }
        if dead {
            crate::natives::units::kill_unit(self, vm, target, source);
        }
    }

    /// A magical heal: EtherealHealBonus times as much on an ethereal unit, as Holy
    /// Light, Heal, Death Coil, Healing Wave, Healing Spray, and Tranquility give
    /// (their abilities' vf267, FUN_6f5d7700, FUN_6f54d8a0); healing items do not.
    pub(crate) fn magic_heal(&mut self, target: u32, amount: f32) {
        let f = if self.is_ethereal(target) { self.misc_f32("EtherealHealBonus", 1.66) } else { 1.0 };
        self.heal(target, amount * f);
    }

    pub(crate) fn heal(&mut self, target: u32, amount: f32) {
        if let Some(u) = self.unit_mut(target) {
            if !u.dead {
                u.life = (u.life + amount).min(u.max_life);
            }
        }
    }

    pub(crate) fn spawn_effect(&mut self, model: &str, x: f32, y: f32) {
        if model.is_empty() {
            return;
        }
        let z = self.ground_z(x, y);
        let e = self.handles.insert_unseen(Obj::Effect(Effect { model: model.to_string(), x, y, z, target: None, destroyed: true, facing: 0.0 }));
        self.dying_effects.push((e, self.time));
    }

    pub(crate) fn profile_art(&self, id: Id, key: &str) -> String {
        self.objects.abilities.get(id).and_then(|o| o.list(key).first().cloned()).unwrap_or_default()
    }

    pub(crate) fn is_undead(&self, h: u32) -> bool {
        self.unit(h).and_then(|u| self.objects.units.get(u.type_id)).is_some_and(|o| o.str("type").to_ascii_lowercase().split(',').any(|c| c.trim() == "undead"))
    }

    pub(crate) fn enemies_in(&self, owner: u8, x: f32, y: f32, r: f32) -> Vec<u32> {
        self.unit_order
            .iter()
            .copied()
            .filter(|&h| self.unit(h).is_some_and(|u| !u.dead && !u.hidden && (u.x - x).hypot(u.y - y) <= r && !crate::natives::players::is_ally(self, owner, u.owner)))
            .collect()
    }

    /// The enemies of `h` reaching within `r` of a point (`units_touching`) that ability
    /// `a`'s targets allow (`area_target_ok`).
    pub(crate) fn spell_enemies_in(&self, h: u32, a: Id, x: f32, y: f32, r: f32) -> Vec<u32> {
        let owner = self.unit(h).map_or(0, |u| u.owner);
        self.units_touching(x, y, r).into_iter().filter(|&t| self.unit(t).is_some_and(|u| !crate::natives::players::is_ally(self, owner, u.owner)) && self.area_target_ok(h, a, t)).collect()
    }

    /// Checks mana and cooldown; returns the interface error key when the cast cannot start.
    pub fn can_cast(&self, h: u32, a: Id) -> Result<(), &'static str> {
        let Some(u) = self.unit(h) else { return Err("") };
        let lvl = self.ability_level(h, a);
        if lvl == 0 {
            return Err("");
        }
        if u.cooldowns.get(&a).copied().unwrap_or(0.0) > 0.0 {
            return Err("Cooldown");
        }
        if u.mana < self.data(a, "Cost", lvl) && !self.cheat(crate::cheats::flag::MANA) {
            return Err("Nomana");
        }
        if u.buffs.iter().any(|b| b.silence) {
            return Err("");
        }
        // Shadowmeld works only at night (measured: by day the original shows its
        // button dimmed, Tyrande's in NightElf02's opening and a new one's at noon).
        if self.ability_code_str(a) == codes::ability::SHADOW_MELD && (6.0..18.0).contains(&self.time_of_day) {
            return Err("");
        }
        Ok(())
    }

    /// One step of a cast order: approach, face, wait for the cast point, then fire.
    pub fn cast_step(&mut self, vm: &mut Vm, h: u32, a: Id, target: u32, x: f32, y: f32, dt: f32) {
        let lvl = self.ability_level(h, a);
        // A Heal order goes on healing its target as its cooldown allows (`heals_on`).
        if lvl > 0 && self.can_cast(h, a) == Err("Cooldown") && self.unit(h).is_some_and(|u| u.casting.is_none()) && self.heals_on(h, a, target) {
            return;
        }
        // (An item's channel goes on with the item spent: a Town Portal's.)
        let channeling = self.unit(h).is_some_and(|u| u.channel.as_ref().is_some_and(|c| c.ability == a));
        if lvl == 0 && !channeling || self.can_cast(h, a).is_err() && self.unit(h).is_some_and(|u| u.casting.is_none()) {
            if let Some(u) = self.unit_mut(h) {
                u.action = Action::Idle;
            }
            return;
        }
        let range = self.data(a, "Rng", lvl);
        let goal = if target != 0 { self.widget_pos(target) } else { Some((x, y)) };
        let Some(goal) = goal else {
            let u = self.unit_mut(h).unwrap();
            u.action = Action::Idle;
            u.casting = None;
            return;
        };
        // A dead target ends the cast, unless the ability is for corpses.
        let for_corpses = self.objects.abilities.get(a).is_some_and(|o| o.level_str("targs", lvl).split(',').any(|t| t.trim().eq_ignore_ascii_case("dead")));
        if target != 0 && self.unit(target).is_some_and(|t| t.dead != for_corpses || t.hidden && for_corpses) {
            self.unit_mut(h).unwrap().action = Action::Idle;
            return;
        }
        let target_size = if target != 0 { self.widget_size(target) } else { 0.0 };
        let Some(u) = self.unit(h) else { return };
        let began = u.casting.is_none();
        if began {
            // Range runs between the caster's and the target unit's edges.
            let d = (goal.0 - u.x).hypot(goal.1 - u.y) - u.collision - target_size;
            // One without a target goes to a unit given it all the same (Cannibalize's
            // corpse, as a computer's ghoul does).
            if (self.targeting(a) != Targeting::None || target != 0) && d > range {
                if u.path.is_empty() || u.repath_timer <= 0.0 {
                    self.path_to(h, goal);
                    // A tree (or other destructable) no way leads near enough to, the
                    // caster already as near as it gets, is given up: it stands there
                    // (measured under Wine: a Paladin casting Eat Tree at the middle
                    // tree of a block of 25 stands at the gap nearest it, its order
                    // gone, the tree whole).
                    let stuck = matches!(self.handles.get(target), Some(crate::types::Obj::Destructable(_)))
                        && self.unit(h).is_some_and(|u| !u.engine_walker() && u.path.last().is_none_or(|e| (e.0 - u.x).hypot(e.1 - u.y) < 1.0));
                    if stuck {
                        let u = self.unit_mut(h).unwrap();
                        u.path.clear();
                        u.action = Action::Idle;
                        u.extra.casting_item = None;
                        crate::sim::set_anim(u, "stand");
                        return;
                    }
                }
                self.walk(h, dt);
                return;
            }
            let u = self.unit_mut(h).unwrap();
            u.path.clear();
            // An item's spell goes off without the holder turning (measured: a Staff of
            // Teleportation used toward the hero's back takes 3.06 seconds, its 3 second
            // delay and no more).
            let from_item = u.extra.casting_item.is_some();
            // (Nor does a structure, which keeps its facing.)
            let structure = u.is_building && !u.extra.uprooted;
            if self.targeting(a) != Targeting::None && !from_item && !structure {
                let u = self.unit_mut(h).unwrap();
                let want = crate::sim::angle_to((u.x, u.y), goal);
                let left = crate::sim::turn(u, want, dt);
                if left.abs() > 15.0 {
                    return;
                }
            }
            let anim = self.objects.abilities.get(a).map(|o| o.str("Animnames").replace(',', " ")).unwrap_or_default();
            let u = self.unit_mut(h).unwrap();
            u.casting = Some((0.0, false));
            u.anim = if anim.is_empty() { "spell".into() } else { anim };
            u.anim_serial = u.anim_serial.wrapping_add(1);
            // The cast begins: channel, then cast.
            let ctx = EventCtx { target_unit: target, spell_ability: crate::objects::id_to_int(a), order_x: goal.0, order_y: goal.1, ..Default::default() };
            self.fire_unit_pair(vm, h, EVENT_PLAYER_UNIT_SPELL_CHANNEL, EVENT_UNIT_SPELL_CHANNEL, ctx.clone());
            self.fire_unit_pair(vm, h, EVENT_PLAYER_UNIT_SPELL_CAST, EVENT_UNIT_SPELL_CAST, ctx);
            // It goes off its cast point after it begins, in that step if that is none
            // (measured: a Mountain King's Storm Bolt, cast point 0.4, begins as ordered
            // and goes off 0.40 seconds after; Wind Walk's buff shows 0.02 after).
        }
        let Some(u) = self.unit(h) else { return };
        let Some((elapsed, fired)) = u.casting else { return };
        // Begun, a cast reaches SpellCastRangeBuffer further; a target that gets
        // beyond that before the spell goes off is followed again (FUN_6f415270).
        if !fired && target != 0 && self.targeting(a) != Targeting::None {
            let d = (goal.0 - u.x).hypot(goal.1 - u.y) - u.collision - target_size;
            if d > range + self.misc_f32("SpellCastRangeBuffer", 300.0) {
                let u = self.unit_mut(h).unwrap();
                u.casting = None;
                crate::sim::set_anim(u, "stand");
                return;
            }
        }
        let Some(u) = self.unit(h) else { return };
        let elapsed = if began { elapsed } else { elapsed + dt };
        let o = self.objects.units.get(u.type_id);
        let (castpt, backsw) = o.map_or((0.3, 0.5), |o| (o.real("castpt"), o.real("castbsw")));
        // Nor does it wait for the holder's cast point.
        let (castpt, backsw) = if u.extra.casting_item.is_some() { (0.0, 0.0) } else { (castpt, backsw) };
        // Possession takes hold its casting time (Cast) after the cast point (measured:
        // a ghost's touches a footman 1.73 seconds after the order, a short walk, its
        // cast point 0.5, and Cast 1 later; ours, without, 0.70).
        let castpt = if self.ability_code_str(a) == codes::ability::POSSESSION { castpt + self.data(a, "Cast", lvl) } else { castpt };
        // Bladestorm, Immolation, and Wind Walk begin at once, without a backswing
        // (measured: Bladestorm's first strike 0.20 seconds after the order, its
        // interval, Immolation's 0.02, and Wind Walk's buff 0.02, though their heroes'
        // cast point is 0.3; each hero's first attack lands 0.35 seconds in, its damage
        // point).
        // Avatar and Divine Shield too (measured: each takes hold 0.1 seconds after the
        // order, its hero's cast point 0.4 or 0.3 not waited), and Mana Shield (measured
        // under Wine: its buff, its mana spent and the Naga's order 0 all in the step it
        // is ordered).
        let instant = matches!(self.ability_code_str(a), codes::ability::BLADE_MASTER_BLADESTORM | codes::ability::DEMON_HUNTER_IMMOLATION | codes::ability::BLADE_MASTER_WIND_WALK | codes::ability::MOUNTAIN_KING_AVATAR | codes::ability::PALADIN_DIVINE_SHIELD | codes::ability::SEA_WITCH_MANA_SHIELD);
        let (castpt, backsw) = if instant { (0.0, 0.0) } else { (castpt, backsw) };
        // Steps of f32 fall short of whole times (twenty 0.02s make 0.39999998).
        if !fired && elapsed >= castpt - 1e-4 {
            // thereisnospoon and thedudeabides.
            let cost = if self.cheat(crate::cheats::flag::MANA) { 0.0 } else { self.data(a, "Cost", lvl) };
            let cool = if self.cheat(crate::cheats::flag::COOLDOWN) { 0.0 } else { self.data(a, "Cool", lvl) };
            let u = self.unit_mut(h).unwrap();
            u.mana -= cost;
            u.cooldowns.insert(a, cool);
            u.casting = Some((elapsed, true));
            let ctx = EventCtx { target_unit: target, spell_ability: crate::objects::id_to_int(a), order_x: goal.0, order_y: goal.1, ..Default::default() };
            self.fire_unit_pair(vm, h, EVENT_PLAYER_UNIT_SPELL_EFFECT, EVENT_UNIT_SPELL_EFFECT, ctx);
            if cost > 0.0 {
                self.mana_flare(vm, h, cost);
            }
            // CasterArt at the caster and TargetArt at the target, as the ability lists.
            let (cx, cy) = self.unit(h).map_or(goal, |u| (u.x, u.y));
            let caster_art = self.profile_art(a, "CasterArt");
            self.spawn_effect(&caster_art, cx, cy);
            if target != 0 {
                let target_art = self.profile_art(a, "TargetArt");
                self.spawn_effect(&target_art, goal.0, goal.1);
            }
            // Its sound (Effectsound: Inner Fire's InnerFireCast, Banish's BanishCaster,
            // Wind Walk's) at the caster, as a unit's cast plays it.
            let sound = self.objects.abilities.get(a).map(|o| o.str("Effectsound")).unwrap_or_default();
            if !sound.is_empty() && self.unit(h).is_some_and(|u| u.extra.casting_item.is_none()) {
                let z = self.ground_z(cx, cy);
                self.requests.push(crate::world::Request::WorldSound { label: sound, x: cx, y: cy, z });
            }
            // An item's spell does what the item does (a Wand of Illusion's image),
            // else what the ability does as a unit's.
            let item = self.unit_mut(h).and_then(|u| u.extra.casting_item.take());
            let item_type = item.and_then(|it| self.item(it).map(|i| i.type_id));
            let handled = match (item, item_type) {
                (Some(it), Some(ty)) => self.item_effect(vm, h, it, ty, target, goal.0, goal.1),
                _ => false,
            };
            if !handled {
                self.ability_effect(vm, h, a, lvl, target, goal);
            }
            if let (Some(it), Some(ty)) = (item, item_type) {
                self.spend_item_use(vm, h, it, ty);
            }
            return;
        }
        let u = self.unit_mut(h).unwrap();
        // A channeled spell holds the caster until it ends (update_channels).
        if u.channel.is_some() {
            u.casting = Some((elapsed, fired));
            return;
        }
        if fired && elapsed >= castpt + backsw - 1e-4 {
            u.casting = None;
            // A Heal ordered goes on while its target is hurt (measured: a Priest told
            // to heal a Water Elemental 225 short heals it every 1.51 seconds, its
            // cooldown and cast point, until told to stop).
            let again = u.extra.resume.is_none() && self.heals_on(h, a, target);
            let u = self.unit_mut(h).unwrap();
            if again {
                crate::sim::set_anim(u, "stand");
                return;
            }
            // An autocast resumes what it interrupted; otherwise the order is done
            // (measured: a Paladin that has cast Divine Shield shows Stop lit, as an
            // idle unit does).
            match u.extra.resume.take() {
                Some(r) => u.action = r,
                None => {
                    u.action = Action::Idle;
                    u.order = Order::default();
                }
            }
            let ctx = EventCtx { target_unit: target, spell_ability: crate::objects::id_to_int(a), order_x: goal.0, order_y: goal.1, ..Default::default() };
            self.queue_unit_event(h, EVENT_PLAYER_UNIT_SPELL_FINISH, EVENT_UNIT_SPELL_FINISH, ctx.clone());
            self.queue_unit_event(h, EVENT_PLAYER_UNIT_SPELL_ENDCAST, EVENT_UNIT_SPELL_ENDCAST, ctx);
            let u = self.unit_mut(h).unwrap();
            u.anim = "stand".into();
            u.anim_serial = u.anim_serial.wrapping_add(1);
        } else {
            u.casting = Some((elapsed, fired));
        }
    }

    /// Whether a unit's Heal order goes on at its target: the target living and a
    /// point or more short.
    fn heals_on(&self, h: u32, a: Id, target: u32) -> bool {
        target != 0 && matches!(self.ability_code_str(a), codes::ability::HEAL | codes::ability::HEAL_CREEP_NORMAL) && self.unit(target).is_some_and(|t| !t.dead && t.max_life - t.life >= 1.0)
    }

    /// Ensnare's buff on a target: its first BuffID on a flyer, its second on another.
    fn ensnare_buff(&self, a: Id, lvl: u32, target: u32) -> Id {
        let ids = self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default();
        let ids: Vec<Id> = ids.split(',').map(|b| id_from_str(b.trim())).filter(|b| b[0] != 0).collect();
        let k = if self.move_kind(target) == crate::pathing::Move::Fly { 0 } else { 1 };
        ids.get(k).or(ids.first()).copied().unwrap_or([0; 4])
    }

    /// What each ability code does when cast.
    /// An ability's effect without a cast (an orb's effect ability).
    pub(crate) fn ability_effect_pub(&mut self, vm: &mut Vm, h: u32, a: Id, lvl: u32, target: u32, at: (f32, f32)) {
        self.ability_effect(vm, h, a, lvl, target, at);
    }

    /// Spell Shield (ANss, an item's): a spell an enemy aims at the bearer is spent
    /// on the shield instead, which then rests for its Cool and shows its Casterart.
    fn spell_shield_blocks(&mut self, caster: u32, target: u32) -> bool {
        let Some(t) = self.unit(target) else { return false };
        let enemy = self.unit(caster).is_some_and(|c| !crate::natives::players::is_ally(self, t.owner, c.owner));
        if !enemy || caster == target {
            return false;
        }
        let shield = t.inventory.iter().filter_map(|&i| self.item(i)).flat_map(|i| self.item_abilities(i.type_id)).find(|&a| self.ability_code_str(a) == codes::ability::SPELL_SHIELD);
        let Some(a) = shield else { return false };
        if self.unit(target).is_some_and(|u| u.cooldowns.get(&a).copied().unwrap_or(0.0) > 0.0) {
            return false;
        }
        let cool = self.data(a, "Cool", 1);
        self.unit_mut(target).unwrap().cooldowns.insert(a, cool);
        let (model, attach) = (self.profile_art(a, "Casterart"), self.profile_art(a, "Casterattach"));
        if !model.is_empty() {
            // Shown for a second, its stand's length.
            let e = self.handles.insert_unseen(Obj::Effect(Effect { model, x: 0.0, y: 0.0, z: 0.0, target: Some((target, attach)), destroyed: false, facing: 0.0 }));
            self.effect_destroys.push((e, self.time + 1.0));
        }
        true
    }

    /// A spell's missile from the caster to its target unit (or point), whose effect
    /// takes hold as it lands (spell_landed).
    fn launch_spell_missile(&mut self, h: u32, a: Id, lvl: u32, target: u32, at: (f32, f32)) {
        let Some((sx, sy)) = self.unit(h).map(|u| (u.x, u.y)) else { return };
        let model = self.profile_art(a, "Missileart");
        let speed = self.profile_art(a, "Missilespeed").trim().parse().unwrap_or(1000.0f32).max(1.0);
        let arc = self.profile_art(a, "Missilearc").trim().parse().unwrap_or(0.0);
        let z = self.ground_z(sx, sy) + 60.0;
        let target = if self.unit(target).is_some() { target } else { 0 };
        self.missiles.push(crate::sim::Missile {
            id: 0,
            source: h,
            target,
            model,
            x: sx,
            y: sy,
            z,
            speed,
            arc,
            damage: 0.0,
            attack_type: String::new(),
            start: (sx, sy),
            spell: Some((a, lvl, 0.0, [0; 4])),
            weapon: None,
            impact: (target == 0).then_some(at),
            bounces: 0,
            hit: Vec::new(),
            stampede: None,
            rock: None,
            reflected: false,
            bullet: None,
        });
    }

    /// A spell's missile lands: its effect takes hold, the target touched with a hit of
    /// nothing as it does, and again after for those that lay a lasting hold (measured:
    /// Shadow Strike shows damage events of 0, 75, and 0 at once; Drunken Haze, Ensnare,
    /// Acid Bomb, and Parasite two of 0; Storm Bolt and Firebolt 0 and their damage only,
    /// Transmute one of 0).
    pub(crate) fn spell_landed(&mut self, vm: &mut Vm, h: u32, a: Id, lvl: u32, target: u32, at: (f32, f32)) {
        self.spell_landing = true;
        self.ability_effect(vm, h, a, lvl, target, at);
        self.spell_landing = false;
        let enemy = self.unit(target).is_some_and(|t| !t.dead && self.unit(h).is_some_and(|c| !crate::natives::players::is_ally(self, t.owner, c.owner)));
        if enemy && !matches!(self.ability_code_str(a), codes::ability::THUNDER_BOLT_CREEP | codes::ability::FIRE_BOLT | codes::ability::ALCHEMIST_TRANSMUTE) {
            self.spell_damage(vm, h, target, 0.0);
        }
    }

    fn ability_effect(&mut self, vm: &mut Vm, h: u32, a: Id, lvl: u32, target: u32, (x, y): (f32, f32)) {
        let code = self.ability_code(a);
        // These fly to their target (Missileart, Missilespeed, Missilearc) and take hold
        // as they land (measured on footmen about 300 away: a Brewmaster's Drunken Haze
        // lands 0.21 seconds after its cast point, a Warden's Shadow Strike 0.25, and a
        // Raider's Ensnare, an Alchemist's Acid Bomb, a granite golem's Storm Bolt, and a
        // salamander lord's Firebolt at 0.81, 0.83, 0.73, and 0.72 seconds after the order,
        // Parasite at 0.26 and 0.43, and an Alchemist's Transmute at 0.83).
        if spell_flies(&code) && !self.spell_landing {
            self.launch_spell_missile(h, a, lvl, target, (x, y));
            return;
        }
        if target != 0 && self.unit(target).is_some() && self.spell_shield_blocks(h, target) {
            return;
        }
        // A spell aimed at an enemy unit touches it with nothing first (measured: Sleep,
        // Entangling Roots, Slow, Faerie Fire, Hex, Polymorph, Curse, and Frost Nova each
        // give their target a damage event of 0 as they take hold; a missile's, as Storm
        // Bolt's and Death Coil's, when it lands; Chain Lightning gives none).
        let enemy_target = target != 0 && self.unit(target).is_some_and(|t| self.unit(h).is_some_and(|c| !crate::natives::players::is_ally(self, t.owner, c.owner)));
        if enemy_target && !matches!(code.as_str(), codes::ability::FARSEER_CHAIN_LIGHTNING | codes::ability::MOUNTAIN_KING_THUNDER_BOLT | codes::ability::DEATH_KNIGHT_DEATH_COIL) {
            self.spell_damage(vm, h, target, 0.0);
        }
        let owner = self.unit(h).map_or(0, |u| u.owner);
        let dur = if self.hero_duration(target) { self.data(a, "HeroDur", lvl) } else { self.data(a, "Dur", lvl) };
        let buff_id = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default().trim());
        let area = self.data(a, "Area", lvl);
        match code.as_str() {
            // Replenish (a Moon Well's Mana Battery): the well's mana mends the target,
            // DataA life a point of it until its life is full, then DataB mana a point
            // (measured: a well of 300 gives an archer at 100 of 245 its 145 for 73, then
            // a Druid of the Talon at 3 mana 114 for the 227 left; the port's did
            // nothing), the Specialart on the target.
            codes::ability::MANA_BATTERY => {
                let (per_life, per_mana) = (self.data(a, "DataA", lvl), self.data(a, "DataB", lvl));
                let Some((missing_life, missing_mana)) = self.unit(target).filter(|t| !t.dead).map(|t| ((t.max_life - t.life).max(0.0), (t.max_mana - t.mana).max(0.0))) else { return };
                let mut pool = self.unit(h).map_or(0.0, |u| u.mana.max(0.0));
                let for_life = if per_life > 0.0 { (missing_life / per_life).min(pool) } else { 0.0 };
                pool -= for_life;
                let for_mana = if per_mana > 0.0 { (missing_mana / per_mana).min(pool) } else { 0.0 };
                pool -= for_mana;
                if let Some(u) = self.unit_mut(h) {
                    u.mana = pool;
                }
                if let Some(t) = self.unit_mut(target) {
                    t.life = (t.life + for_life * per_life).min(t.max_life);
                    t.mana = (t.mana + for_mana * per_mana).min(t.max_mana);
                }
                let (model, attach) = (self.profile_art(a, "Specialart"), self.profile_art(a, "Specialattach"));
                if !model.is_empty() {
                    let e = self.handles.insert_unseen(Obj::Effect(Effect { model, x: 0.0, y: 0.0, z: 0.0, target: Some((target, attach)), destroyed: false, facing: 0.0 }));
                    self.effect_destroys.push((e, self.time + 1.0));
                }
            }
            // Entangle Gold Mine: the mine is entangled after the casting time.
            codes::ability::ENTANGLE => {
                let cast = self.data(a, "Cast", lvl);
                self.pending_entangles.push((self.time + cast, h, target));
            }
            // Storm Bolt: a missile that deals DataA damage and stuns.
            codes::ability::MOUNTAIN_KING_THUNDER_BOLT => {
                let model = self.profile_art(a, "Missileart");
                let speed = self.profile_art(a, "Missilespeed").parse().unwrap_or(1000.0);
                let src = self.unit(h).unwrap();
                let (sx, sy) = (src.x, src.y);
                let z = self.ground_z(sx, sy) + 60.0;
                self.missiles.push(crate::sim::Missile {
                    id: 0,
                    source: h,
                    target,
                    model,
                    x: sx,
                    y: sy,
                    z,
                    speed,
                    arc: 0.0,
                    damage: self.data(a, "DataA", lvl),
                    attack_type: String::new(),
                    start: (sx, sy),
                    spell: Some((a, lvl, dur, buff_id)),
                    weapon: None,
                    impact: None,
                    bounces: 0,
                    hit: Vec::new(),
                    stampede: None,
                    rock: None,
                    reflected: false,
                    bullet: None,
                });
            }
            // Thunder Clap: area damage (DataA) and slow (DataC movement, DataD attack).
            codes::ability::MOUNTAIN_KING_THUNDER_CLAP | codes::ability::CHIEFTAIN_WAR_STOMP => {
                let (cx, cy) = self.unit(h).map_or((x, y), |u| (u.x, u.y));
                let dmg = self.data(a, "DataA", lvl);
                // Those its targets allow: ground units, not machines.
                for t in self.spell_enemies_in(h, a, cx, cy, area) {
                    self.spell_damage(vm, h, t, dmg);
                    let d = if self.hero_duration(t) { self.data(a, "HeroDur", lvl) } else { self.data(a, "Dur", lvl) };
                    let mut b = Buff { id: buff_id, ability: a, level: lvl, caster: h, remaining: d, ..Default::default() };
                    if code == codes::ability::CHIEFTAIN_WAR_STOMP {
                        b.stun = true;
                    } else {
                        b.move_factor = -self.data(a, "DataC", lvl);
                        b.attack_factor = -self.data(a, "DataD", lvl);
                    }
                    self.apply_buff(t, b);
                }
                let art = self.profile_art(a, "CasterArt");
                self.spawn_effect(&art, cx, cy);
            }
            // Holy Light: heals living allies (DataA) or damages undead enemies (half).
            codes::ability::PALADIN_HOLY_LIGHT => {
                let amount = self.data(a, "DataA", lvl);
                if self.is_undead(target) {
                    self.spell_damage(vm, h, target, amount / 2.0);
                } else {
                    self.magic_heal(target, amount);
                }
                let art = self.profile_art(a, "TargetArt");
                if let Some((tx, ty)) = self.widget_pos(target) {
                    self.spawn_effect(&art, tx, ty);
                }
            }
            // Divine Shield: invulnerable for the duration.
            codes::ability::PALADIN_DIVINE_SHIELD => {
                let d = self.data(a, "Dur", lvl).max(self.data(a, "HeroDur", lvl));
                self.apply_buff(h, Buff { id: buff_id, ability: a, level: lvl, caster: h, remaining: d, invulnerable: true, ..Default::default() });
            }
            // Heal: restores DataA hit points.
            codes::ability::HEAL | codes::ability::HEAL_CREEP_NORMAL => self.magic_heal(target, self.data(a, "DataA", lvl)),
            // Death Coil: heals undead allies (DataA) or damages living enemies (half).
            // Death Coil: a missile (Missilespeed) that heals an undead target DataA or
            // harms another half that as it lands (measured: 100 to a footman 0.67
            // seconds after the order, with its touch).
            codes::ability::DEATH_KNIGHT_DEATH_COIL => {
                let model = self.profile_art(a, "Missileart");
                let speed = self.profile_art(a, "Missilespeed").parse().unwrap_or(1100.0);
                let src = self.unit(h).unwrap();
                let (sx, sy) = (src.x, src.y);
                let z = self.ground_z(sx, sy) + 60.0;
                self.missiles.push(crate::sim::Missile {
                    id: 0,
                    source: h,
                    target,
                    model,
                    x: sx,
                    y: sy,
                    z,
                    speed,
                    arc: 0.0,
                    damage: self.data(a, "DataA", lvl),
                    attack_type: String::new(),
                    start: (sx, sy),
                    spell: Some((a, lvl, 0.0, [0; 4])),
                    weapon: None,
                    impact: None,
                    bounces: 0,
                    hit: Vec::new(),
                    stampede: None,
                    rock: None,
                    reflected: false,
                    bullet: None,
                });
            }
            // Frost Nova: target damage (DataB), area damage (DataA), and a slow.
            // Frost Nova: a touch of nothing on the target, then DataA to each enemy in
            // the area, then DataB to the target (measured: the target's damage events
            // read 0, then 50 with its neighbor's, then 100).
            codes::ability::LICH_FROST_NOVA => {
                let (tx, ty) = self.widget_pos(target).unwrap_or((x, y));
                for t in self.enemies_in(owner, tx, ty, area) {
                    self.spell_damage(vm, h, t, self.data(a, "DataA", lvl));
                    let d = if self.hero_duration(t) { self.data(a, "HeroDur", lvl) } else { self.data(a, "Dur", lvl) };
                    self.apply_buff(t, Buff { id: buff_id, ability: a, level: lvl, caster: h, remaining: d, move_factor: -0.5, attack_factor: -0.25, ..Default::default() });
                }
                self.spell_damage(vm, h, target, self.data(a, "DataB", lvl));
            }
            // Slow: movement (DataA) and attack speed (DataB) factors.
            codes::ability::SLOW => self.apply_buff(target, Buff { id: buff_id, ability: a, level: lvl, caster: h, remaining: dur, move_factor: -self.data(a, "DataA", lvl), attack_factor: -self.data(a, "DataB", lvl), ..Default::default() }),
            // Bloodlust: attack speed (DataA) and movement (DataB) factors.
            // Frenzy: the caster attacks DataA faster for Dur.
            codes::ability::FRENZY => self.apply_buff(h, Buff { id: buff_id, ability: a, level: lvl, caster: h, remaining: dur.max(self.data(a, "Dur", lvl)), attack_factor: self.data(a, "DataA", lvl), ..Default::default() }),
            codes::ability::BLOODLUST => self.apply_buff(target, Buff { id: buff_id, ability: a, level: lvl, caster: h, remaining: dur, attack_factor: self.data(a, "DataA", lvl), move_factor: self.data(a, "DataB", lvl), ..Default::default() }),
            // Inner Fire: damage factor (DataA) and armor (DataB).
            codes::ability::INNER_FIRE => self.apply_buff(target, Buff { id: buff_id, ability: a, level: lvl, caster: h, remaining: dur, damage_factor: self.data(a, "DataA", lvl), armor: self.data(a, "DataB", lvl), ..Default::default() }),
            // Ensnare, Web, and Entangling Roots hold the target in place.
            // Entangling Roots strikes DataA once a second, the first at once (measured: a
            // footman rooted at 0.70 seconds takes 15 at 0.71, 1.71, and on to 8.71), and
            // its target cannot attack (measured: a creep footman hitting a Mountain Giant
            // stops for the roots' 9 seconds, the giant's life still).
            // (Ensnare's buffs are the air one, then the ground one: Bena, Beng.)
            codes::ability::ENSNARE | codes::ability::WEB | codes::ability::KEEPER_ENTANGLING_ROOTS => {
                let roots = code == codes::ability::KEEPER_ENTANGLING_ROOTS;
                let id = if code == codes::ability::ENSNARE { self.ensnare_buff(a, lvl, target) } else { buff_id };
                self.apply_buff(target, Buff { id, ability: a, level: lvl, caster: h, remaining: dur, move_factor: -1.0, dps: if roots { self.data(a, "DataA", lvl) } else { 0.0 }, dps_every: 1.0, dps_next: 0.0, disarm: if roots { 3 } else { 0 }, ..Default::default() })
            }
            // Hurl Boulder, Firebolt, and similar: damage and stun.
            codes::ability::THUNDER_BOLT_CREEP | codes::ability::FIRE_BOLT => {
                self.spell_damage(vm, h, target, self.data(a, "DataA", lvl));
                self.apply_buff(target, Buff { id: buff_id, ability: a, level: lvl, caster: h, remaining: dur, stun: true, ..Default::default() });
            }
            other => {
                if !self.unit_spell_effect(vm, h, a, lvl, other, target, (x, y)) && !self.hero_spell_effect(vm, h, a, lvl, other, target, (x, y)) && !self.spell_effect(vm, h, a, lvl, other, target, (x, y)) {
                    log::debug!("ability {other} has no effect yet");
                }
            }
        }
    }

    /// A chance ability's roll by pseudo-random distribution (FUN_6f600930): the chance,
    /// to the nearest 5%, picks a constant C from the original's table, and the ability
    /// goes off when a uniform roll is at most C times the attempts since it last did.
    pub(crate) fn prd_roll(&mut self, h: u32, a: Id, chance_pct: f32) -> bool {
        const C: [u32; 21] = [0, 38, 147, 320, 547, 819, 1126, 1461, 1815, 2184, 2562, 2953, 3333, 3781, 4204, 4607, 5000, 5799, 6667, 7714, 10000];
        let i = ((chance_pct * 0.2 + 0.5) as i32).clamp(0, 20) as usize;
        let c = C[i] as f32 / 10000.0;
        let n = self.unit(h).and_then(|u| u.extra.prd.iter().find(|e| e.0 == a).map(|e| e.1)).unwrap_or(1);
        let hit = c * n as f32 >= self.rng.real(0.0, 1.0);
        if let Some(u) = self.unit_mut(h) {
            let next = if hit { 1 } else { n + 1 };
            match u.extra.prd.iter_mut().find(|e| e.0 == a) {
                Some(e) => e.1 = next,
                None => u.extra.prd.push((a, next)),
            }
        }
        hit
    }

    /// Passive attack modifiers: Bash, Critical Strike, and Demolish.  Returns the hit's
    /// damage and Bash's bonus damage, and applies stuns.
    pub fn on_attack_passives(&mut self, attacker: u32, target: u32, damage: f32) -> (f32, f32) {
        let Some(u) = self.unit(attacker) else { return (damage, 0.0) };
        let abilities = u.abilities.clone();
        let mut damage = damage;
        let mut bonus = 0.0;
        for (a, lvl) in abilities {
            let lvl = lvl.max(1) as u32;
            match self.ability_code_str(a) {
                // Bash: DataA% chance; DataC bonus damage; stun for Dur/HeroDur.
                codes::ability::MOUNTAIN_KING_BASH => {
                    // Its bonus is a damage of its own, armor not counted, before the
                    // blow's (measured: a Mountain King's bash shows 25.000 on a footman
                    // of armor 2, then the blow).
                    if self.prd_roll(attacker, a, self.data(a, "DataA", lvl)) {
                        bonus += self.data(a, "DataC", lvl);
                        let d = if self.hero_duration(target) { self.data(a, "HeroDur", lvl) } else { self.data(a, "Dur", lvl) };
                        let buff = id_from_str(self.objects.abilities.get(a).map(|o| o.level_str("BuffID", lvl)).unwrap_or_default().trim());
                        self.apply_buff(target, Buff { id: buff, ability: a, level: lvl, caster: attacker, remaining: d, stun: true, ..Default::default() });
                    }
                }
                // Drunken Brawler: DataA% chance to deal DataB times damage.
                codes::ability::BREWMASTER_DRUNKEN_BRAWLER => {
                    if self.prd_roll(attacker, a, self.data(a, "DataA", lvl)) {
                        damage = damage * self.data(a, "DataB", lvl) + self.data(a, "DataC", lvl);
                    }
                }
                // Demolish: on what it allows, a DataA% chance to deal DataB times damage
                // to structures, DataC to units, and DataD to Heroes (none when zero).
                codes::ability::TINKERER_DEMOLISH_LEVEL_0 if self.cast_target_error(attacker, a, target).is_none() => {
                    let (building, hero) = self.unit(target).map_or((false, false), |t| (t.is_building, t.is_hero));
                    let factor = self.data(a, if building { "DataB" } else if hero { "DataD" } else { "DataC" }, lvl);
                    if factor > 0.0 && self.prd_roll(attacker, a, self.data(a, "DataA", lvl)) {
                        damage *= factor;
                    }
                }
                // Critical Strike: DataA% chance to deal DataB times damage.
                codes::ability::BLADE_MASTER_CRITICAL_STRIKE => {
                    if self.prd_roll(attacker, a, self.data(a, "DataA", lvl)) {
                        damage = damage * self.data(a, "DataB", lvl) + self.data(a, "DataC", lvl);
                    }
                }
                _ => {}
            }
        }
        (damage, bonus)
    }

    /// Evasion: whether the target dodges this attack.
    pub fn evades(&mut self, target: u32) -> bool {
        let Some(u) = self.unit(target) else { return false };
        let abilities = u.abilities.clone();
        for (a, lvl) in abilities {
            let code = self.ability_code(a);
            if code == codes::ability::DEMON_HUNTER_EVASION || code == codes::ability::BREWMASTER_DRUNKEN_BRAWLER {
                let chance = self.data(a, if code == codes::ability::BREWMASTER_DRUNKEN_BRAWLER { "DataD" } else { "DataA" }, lvl.max(1) as u32) * 100.0;
                if (self.rng.int(1, 100) as f32) <= chance {
                    return true;
                }
            }
        }
        false
    }
}

/// Mana Shield: the shielded share of damage comes off mana while it lasts, `per`
/// damage a point of mana (the tooltip's "absorbs 2 damage per point of mana"); returns
/// the damage left for life.
pub(crate) fn mana_shield(u: &mut Unit, dmg: f32) -> f32 {
    let Some((per, frac)) = u.buffs.iter().find(|b| b.mana_shield.1 > 0.0).map(|b| b.mana_shield) else { return dmg };
    let shielded = dmg * frac;
    let cost = shielded / per.max(0.01);
    let paid = cost.min(u.mana);
    u.mana -= paid;
    // Its mana spent, the shield goes down ("absorbs damage ... until the mana runs out").
    if u.mana <= 0.0 {
        if let Some(b) = u.buffs.iter_mut().find(|b| b.mana_shield.1 > 0.0) {
            b.remaining = 0.0;
        }
    }
    let absorbed = if cost > 0.0 { shielded * paid / cost } else { shielded };
    dmg - absorbed
}

/// The abilities `World::aura_grants` gives buffs for, by code.
const AURA_CODES: &[&str] = &[
    codes::ability::PALADIN_DEVOTION_AURA,
    codes::ability::ARCH_MAGE_BRILLIANCE_AURA,
    codes::ability::DEATH_KNIGHT_UNHOLY_AURA,
    codes::ability::CHIEFTAIN_ENDURANCE_AURA,
    codes::ability::PRIESTESS_TRUESHOT_AURA,
    codes::ability::DREADLORD_VAMPIRIC_AURA,
    codes::ability::KEEPER_THORNS_AURA,
    codes::ability::AURA_REGENERATION_WARD,
    codes::ability::MANA_REGENERATION_AURA,
    codes::ability::TINKERER_ENGINEERING_UPGRADE,
    codes::ability::AURA_WAR_DRUMS,
    codes::ability::COMMAND_AURA,
    codes::ability::AURA_SLOW,
];
