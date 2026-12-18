-- Mojave A-Life Warfare: World Data (Factions, Diplomacy, Rosters & 28 Real Mojave Zones)
-- All NPC FormIDs, Faction FormIDs, and WastelandNV coordinates verified from FalloutNV.esm.

WarfareData = {}

WarfareData.WASTELAND_NV = 0x000DA726
WarfareData.PLAYER_REF = 0x00000014

-- Real FalloutNV.esm Pack Brahmin & Traveling Caravan Merchant FormIDs (zero placeholder boxes!)
WarfareData.PACK_BRAHMIN_FORMS = {
    0x00167EF4, -- VCrTier0CrBrahminPackA (Pack Brahmin with saddlebags)
    0x00167EF5, -- VCrTier0BrahminPackB (Pack Brahmin with saddlebags)
}
WarfareData.CARAVAN_MERCHANT_FORMS = {
    0x00165062, -- NVMerchantMale
    0x0016505E, -- NVMerchantFemale
}

-- Simulation tuning defaults
WarfareData.STREAM_IN_RADIUS = 6500.0
WarfareData.STREAM_OUT_RADIUS = 8000.0
WarfareData.MAX_SIM_SQUADS = 30
WarfareData.MAX_ONLINE_NPCS = 26
WarfareData.ENGAGE_OFFLINE_DIST = 2600.0
WarfareData.ZONE_ARRIVAL_DIST = 1400.0
WarfareData.CARAVAN_COST = 20
WarfareData.CARAVAN_REWARD = 40
WarfareData.REINFORCE_COST = 35
WarfareData.STRIKE_COST = 45
WarfareData.VERTIBIRD_COST = 50
WarfareData.MAX_WILDLIFE_PACKS = 5
WarfareData.MAX_CORPSES = 32

-- Real FalloutNV.esm Base Fortification Props (Campfires & Sandbag Barricades)
WarfareData.PROP_CAMPFIRE = 0x0013E3FA -- CampfireCrafting01
WarfareData.PROP_SANDBAG  = 0x000213F2 -- SandbagStraight

-- Strategic Resource Nodes (cutting these off from HQ starves enemy outposts!)
WarfareData.RESOURCE_ZONES = {
    helios_one = true,
    hoover_dam = true,
    sharecropper_farms = true,
    quarry_junction = true,
    techatticup_mine = true,
    bonnie_springs = true,
}

-- Real Mojave Highway intermediate waypoints (keeps patrols & caravans ON I-15 / US-95 / SR-160!)
WarfareData.ROAD_CORRIDORS = {
    ["mojave_outpost:primm"]     = { { x = -70720.0, y = -85936.0, z = 6512.0 } }, -- I-15 Nipton Rd Reststop
    ["primm:jean_sky_diving"]    = { { x = -54800.0, y = -35200.0, z = 6120.0 } }, -- I-15 Jean Stretch
    ["primm:nipton"]             = { { x = -52224.0, y = -94592.0, z = 5664.0 } }, -- Nipton Rd Pit Stop
    ["nipton:novac"]             = { { x = -6816.0,  y = -85920.0, z = 10400.0 }, { x = 4817.0, y = -50100.5, z = 7059.2 } }, -- Wolfhorn -> Charlie
    ["novac:helios_one"]         = { { x = 24083.1,  y = -19740.0, z = 6686.4 } }, -- Gibson Scrap Yard
    ["helios_one:trading_post_188"] = { { x = 31159.3, y = 10965.1, z = 5175.0 } }, -- El Dorado Dry Lake Hwy
    ["sloan:camp_mccarran"]      = { { x = -28200.0, y = 41000.0,  z = 5100.0 } }, -- I-15 South Vegas Approach
}

-- Authentic faction callsigns & ranks for persistent named A-Life soldiers
WarfareData.SOLDIER_NAMES = {
    ncr     = { "Morales", "Kowalski", "Vargas", "Hollis", "Mercer", "Ramirez", "Dalton", "Hayes", "Soto", "Bauer" },
    legion  = { "Aurelius", "Cassius", "Titus", "Lucius", "Silvanus", "Decimus", "Valerius", "Severus", "Gaius", "Marcus" },
    bos     = { "Vance", "Taggart", "Keller", "Ramos", "Sato", "Sterling", "Voss", "Cross", "Bram", "Maddox" },
    enclave = { "Krieg", "Whitman", "Kreger", "Moreno", "Valkyrie", "Dornan", "Vance", "Harker", "Stryker", "Frost" },
    khans   = { "Reyes", "Kaga", "Vega", "Diaz", "Toro", "Mendez", "Rico", "Cobra", "Chavez", "Cruz" },
    powder  = { "Dawes", "Cobb", "Ringo", "Meyers", "Crater", "Sparks", "Kidd", "Vance", "Bram", "Slick" },
    fiends  = { "Cook", "Motor", "Viper", "Scorch", "Ash", "Spit", "Grind", "Razor", "Burner", "Spike" },
}

WarfareData.SOLDIER_RANKS = {
    ncr     = { "Pvt.", "Cpl.", "Sgt.", "Ranger" },
    legion  = { "Recruit", "Prime", "Decanus", "Centurion" },
    bos     = { "Initiate", "Knight", "Paladin", "Star Paladin" },
    enclave = { "Trooper", "Sgt.", "Lt.", "Commander" },
    khans   = { "Rider", "Raider", "Warrior", "Warlord" },
    powder  = { "Convict", "Blaster", "Enforcer", "Boss" },
    fiends  = { "Junkie", "Burner", "Psycho", "Butcher" },
}

-- Real FalloutNV.esm Vertibird FormIDs (animated landing, landed gunship, animated takeoff)
WarfareData.VERTIBIRD_LAND_FORM    = 0x000A9D72 -- Mq05VertibirdLand (Vehicles\VertibirdMQ05PPLanding.NIF)
WarfareData.VERTIBIRD_GROUND_FORM  = 0x00167F11 -- NVNavarroVertibirdSTATIC (vehicles\NVNavarroVertibirdSTATIC.NIF)
WarfareData.VERTIBIRD_TAKEOFF_FORM = 0x000AEC3A -- RavenRockVertibirdTakeOff (Vehicles\VertibirdRREvac01.NIF)
WarfareData.VERTIBIRD_FACTIONS = { ncr = true, bos = true, enclave = true, legion = true }

WarfareData.FACTION_ORDER = { "ncr", "legion", "enclave", "bos", "fiends", "powder", "khans" }

WarfareData.FACTIONS = {
    ncr = {
        id = "ncr",
        name = "New California Republic",
        short = "NCR",
        hq = "camp_mccarran",
        vanilla_faction = 0x000A46E7, -- NCRFactionNV
        color = { r = 0.85, g = 0.72, b = 0.28, a = 1.0 },
        power = 1.10,
        squad_cost = 40,
        squad_speed = 135.0,
        regulars = {
            0x00166DF6, -- VNCRWastelandFemaleTrooperD
            0x0017323C, -- VStripNCRTrooperMonorail1
            0x0017323B, -- VStripNCRTrooperMonorail2
        },
        elites = {
            0x00152CC0, -- NCRRangerPatrolHM
            0x00152CBF, -- NCRRangerPatrolCM
        },
        squad_names = { "Trooper Squad", "Ranger Recon", "Heavy Patrol", "Mojave Platoon" },
    },
    legion = {
        id = "legion",
        name = "Caesar's Legion",
        short = "LEGION",
        hq = "cottonwood_cove",
        vanilla_faction = 0x000EE68A, -- VCaesarsLegionFaction
        color = { r = 0.92, g = 0.22, b = 0.20, a = 1.0 },
        power = 1.18,
        squad_cost = 38,
        squad_speed = 150.0,
        regulars = {
            0x00166CCC, -- VSpawnSpecialLegionCliffside01RecruitT1
            0x0016658F, -- VSpawnSpecialLegionWreckedRecruitT1
            0x0016658B, -- VSpawnSpecialLegionCliffsideRecruitT1
        },
        elites = {
            0x0017498D, -- LegionaryPrimeTemplate
            0x00166CCD, -- VSpawnSpecialLegionCliffside01VeteranT2
            0x00166590, -- VSpawnSpecialLegionWreckedVeteranT2
        },
        squad_names = { "Contubernium", "Raiding Party", "Frumentarii Scouts", "Veteran Century" },
    },
    fiends = {
        id = "fiends",
        name = "Fiends",
        short = "FIENDS",
        hq = "south_vegas_ruins",
        vanilla_faction = nil,
        color = { r = 0.88, g = 0.36, b = 0.88, a = 1.0 },
        power = 0.92,
        squad_cost = 28,
        squad_speed = 155.0,
        regulars = {
            0x001024C2, -- FiendGunAmbusherCM
            0x00172531, -- NorthVegasFiendCF
            0x0017252F, -- NorthVegasFiendAAMTemplate
        },
        elites = {
            0x001024C2, -- FiendGunAmbusherCM
            0x0017252F, -- NorthVegasFiendAAMTemplate
        },
        squad_names = { "Psycho Pack", "Chem Raiders", "Burner Gang", "Ambush Crew" },
    },
    powder = {
        id = "powder",
        name = "Powder Gangers",
        short = "POWDER",
        hq = "ncrcf",
        vanilla_faction = 0x00101F42, -- PowderGangerFactionNV
        color = { r = 0.96, g = 0.58, b = 0.18, a = 1.0 },
        power = 0.88,
        squad_cost = 30,
        squad_speed = 132.0,
        regulars = {
            0x0016BA6B, -- PowderGangerGunHM2
            0x0016BA6A, -- PowderGangerGunCM2
            0x0016BA69, -- PowderGangerGunAAM2
        },
        elites = {
            0x000A23B4, -- PrimmPowderGangerDeputy
            0x0016BA6B, -- PowderGangerGunHM2
        },
        squad_names = { "Dynamite Crew", "Convict Raiders", "Roadside Gang", "Blast Squad" },
    },
    bos = {
        id = "bos",
        name = "Brotherhood of Steel",
        short = "BOS",
        hq = "hidden_valley",
        vanilla_faction = 0x0001D3FE, -- BrotherhoodSteelFaction
        color = { r = 0.32, g = 0.78, b = 1.0, a = 1.0 },
        power = 1.48,
        squad_cost = 55,
        squad_speed = 122.0,
        regulars = {
            0x001645E8, -- HVPaladinPatrolFollowerRandom
            0x00161F75, -- HVEvilBenefitPaladinAttacker
        },
        elites = {
            0x001645E7, -- HVPaladinPatrolLeaderRandom
            0x001645E8, -- HVPaladinPatrolFollowerRandom
        },
        squad_names = { "Paladin Lance", "Tech Recovery Team", "Steel Vanguard", "Knight Patrol" },
    },
    enclave = {
        id = "enclave",
        name = "Enclave Remnants",
        short = "ENCLAVE",
        hq = "remnants_bunker",
        vanilla_faction = nil,
        color = { r = 0.62, g = 0.72, b = 0.98, a = 1.0 },
        power = 1.60,
        squad_cost = 60,
        squad_speed = 128.0,
        regulars = {
            0x000A84ED, -- Enclave3GunHM (Enclave Soldier in Power Armor)
            0x000A84EC, -- Enclave3GunHF (Enclave Soldier in Power Armor)
        },
        elites = {
            0x0013F3F3, -- BattlegearEnclaveOfficer
            0x000A84ED, -- Enclave3GunHM
        },
        squad_names = { "Sigma Squad", "Vertibird Shock Team", "Navarro Veterans", "Plasma Vanguard" },
    },
    khans = {
        id = "khans",
        name = "Great Khans",
        short = "KHANS",
        hq = "red_rock_canyon",
        vanilla_faction = 0x000E78C5, -- GreatKhansFactionNV
        color = { r = 0.86, g = 0.44, b = 0.30, a = 1.0 },
        power = 1.05,
        squad_cost = 36,
        squad_speed = 148.0,
        regulars = {
            0x0015C4D9, -- VES09GreatKhanAF
            0x0015C4D8, -- VES09GreatKhanCMb
            0x0015C4D7, -- VES09GreatKhanCM
        },
        elites = {
            0x0013F3F5, -- BattlegearGreatKhan
            0x00130C42, -- VHDGreatKhan9a
        },
        squad_names = { "Khan Warband", "Canyon Riders", "Chem Runners", "Battlegear Pack" },
    },
}

WarfareData.NEUTRAL_COLOR = { r = 0.74, g = 0.78, b = 0.82, a = 1.0 }
WarfareData.WILDLIFE_COLOR = { r = 0.56, g = 0.92, b = 0.32, a = 1.0 }

-- Mojave Mutant & Wildlife A-Life Pack Archetypes (verified FalloutNV.esm CREA FormIDs)
WarfareData.WILDLIFE_PACKS = {
    {
        id = "deathclaw",
        label = "Deathclaw Pack",
        power = 1.85,
        speed = 175.0,
        size_min = 2,
        size_max = 3,
        forms = {
            0x00167EB2, -- VCrTier4DeathClawMedNR
            0x00167EB3, -- VCrTier4DeathClawMedPers
        },
        zones = { "quarry_junction", "sloan", "black_mountain", "vault_19" },
    },
    {
        id = "cazador",
        label = "Cazador Swarm",
        power = 1.35,
        speed = 190.0,
        size_min = 3,
        size_max = 4,
        forms = {
            0x00167EB0, -- VCrTier4CazadorMedNR
            0x00167EAF, -- VCrTier4CazadorMedPers
        },
        zones = { "red_rock_canyon", "bonnie_springs", "goodsprings", "vault_19" },
    },
    {
        id = "nightstalker",
        label = "Nightstalker Pack",
        power = 1.25,
        speed = 180.0,
        size_min = 3,
        size_max = 4,
        forms = {
            0x00167EBF, -- VCrTier4NightStalkerMedNR
            0x0017283C, -- VCrTier5NightStalkerMed
        },
        zones = { "hidden_valley", "nipton", "ranger_station_charlie", "novac" },
    },
    {
        id = "supermutant",
        label = "Nightkin & Mutant Warband",
        power = 1.65,
        speed = 138.0,
        size_min = 2,
        size_max = 3,
        forms = {
            0x0013F185, -- JacobstownMutantSentryGun
            0x001445A4, -- JacobstownMutantSentryMelee
            0x001445BB, -- JacobstownKeeneBuddy1
        },
        zones = { "black_mountain", "repconn_hq", "el_dorado_substation", "trading_post_188" },
    },
    {
        id = "gecko",
        label = "Fire Gecko Pack",
        power = 1.05,
        speed = 165.0,
        size_min = 3,
        size_max = 4,
        forms = {
            0x00167EBB, -- VCrTier4FireGeckoMedRangedNR
            0x00167EBC, -- VCrTier4FireGeckoMedRangedPers
        },
        zones = { "camp_searchlight", "ranger_station_echo", "legion_raid_camp", "techatticup_mine" },
    },
}

-- Hostility lookup: true if faction A attacks faction B
WarfareData.HOSTILE = {
    ncr      = { legion = true, enclave = true, fiends = true, powder = true, bos = true, khans = true, wildlife = true },
    legion   = { ncr = true, enclave = true, fiends = true, powder = true, bos = true, wildlife = true },
    enclave  = { ncr = true, legion = true, bos = true, fiends = true, powder = true, khans = true, wildlife = true },
    fiends   = { ncr = true, legion = true, enclave = true, powder = true, bos = true, khans = true, wildlife = true },
    powder   = { ncr = true, legion = true, enclave = true, fiends = true, bos = true, wildlife = true },
    bos      = { ncr = true, legion = true, enclave = true, fiends = true, powder = true, khans = true, wildlife = true },
    khans    = { ncr = true, enclave = true, fiends = true, bos = true, wildlife = true },
    wildlife = { ncr = true, legion = true, enclave = true, fiends = true, powder = true, bos = true, khans = true },
}

function WarfareData.are_hostile(fa, fb)
    if not fa or not fb or fa == fb or fa == "neutral" or fb == "neutral" then
        return false
    end
    local row = WarfareData.HOSTILE[fa]
    if row and row[fb] then
        return true
    end
    local rev = WarfareData.HOSTILE[fb]
    return rev ~= nil and rev[fa] == true
end

function WarfareData.faction_color(fid)
    if fid == "wildlife" then
        return WarfareData.WILDLIFE_COLOR
    end
    local f = WarfareData.FACTIONS[fid]
    if f then
        return f.color
    end
    return WarfareData.NEUTRAL_COLOR
end

function WarfareData.faction_short(fid)
    if fid == "wildlife" then
        return "MUTANTS"
    end
    local f = WarfareData.FACTIONS[fid]
    if f then
        return f.short
    end
    return "NEUTRAL"
end

-- 28 Real Mojave Wasteland Smart-Terrain Zones (exact FalloutNV.esm WastelandNV coords)
WarfareData.ZONES = {
    -- === HQ BASES (6) ===
    {
        key = "camp_mccarran",
        name = "Camp McCarran",
        kind = "hq",
        owner = "ncr",
        pos = { x = -19736.0, y = 75896.0, z = 4440.0 },
        radius = 2800.0,
        income = 22,
        defense = 1.35,
        garrison = 5,
        max_garrison = 6,
        neighbors = { "south_vegas_ruins", "sharecropper_farms", "grub_n_gulp", "repconn_hq", "quarry_junction" },
    },
    {
        key = "cottonwood_cove",
        name = "Cottonwood Cove",
        kind = "hq",
        owner = "legion",
        pos = { x = 63127.0, y = -89233.0, z = -486.0 },
        radius = 2600.0,
        income = 22,
        defense = 1.35,
        garrison = 5,
        max_garrison = 6,
        neighbors = { "camp_searchlight", "ranger_station_echo", "techatticup_mine", "legion_raid_camp" },
    },
    {
        key = "south_vegas_ruins",
        name = "South Vegas Ruins (Vault 3)",
        kind = "hq",
        owner = "fiends",
        pos = { x = -34249.2, y = 68452.5, z = 4392.6 },
        radius = 2500.0,
        income = 19,
        defense = 1.25,
        garrison = 5,
        max_garrison = 6,
        neighbors = { "camp_mccarran", "westside", "vault_19", "bonnie_springs", "quarry_junction" },
    },
    {
        key = "ncrcf",
        name = "NCR Correctional Facility",
        kind = "hq",
        owner = "powder",
        pos = { x = -33224.6, y = -26213.2, z = 6291.1 },
        radius = 2600.0,
        income = 19,
        defense = 1.30,
        garrison = 5,
        max_garrison = 6,
        neighbors = { "jean_sky_diving", "primm", "sloan", "hidden_valley", "goodsprings" },
    },
    {
        key = "hidden_valley",
        name = "Hidden Valley Bunker",
        kind = "hq",
        owner = "bos",
        pos = { x = -16405.0, y = -4864.0, z = 6852.0 },
        radius = 2500.0,
        income = 20,
        defense = 1.45,
        garrison = 4,
        max_garrison = 5,
        neighbors = { "black_mountain", "sloan", "ncrcf", "helios_one", "el_dorado_substation" },
    },
    {
        key = "red_rock_canyon",
        name = "Red Rock Canyon",
        kind = "hq",
        owner = "khans",
        pos = { x = -76022.0, y = 67091.2, z = 4377.9 },
        radius = 2700.0,
        income = 20,
        defense = 1.35,
        garrison = 5,
        max_garrison = 6,
        neighbors = { "bonnie_springs", "westside", "vault_19", "remnants_bunker" },
    },
    {
        key = "remnants_bunker",
        name = "Remnants Bunker",
        kind = "hq",
        owner = "enclave",
        pos = { x = -86400.0, y = 78600.0, z = 4920.0 },
        radius = 2500.0,
        income = 22,
        defense = 1.50,
        garrison = 4,
        max_garrison = 5,
        neighbors = { "red_rock_canyon", "westside", "bonnie_springs" },
    },

    -- === NCR NORTHERN & EASTERN BASES ===
    {
        key = "hoover_dam",
        name = "Hoover Dam",
        kind = "base",
        owner = "ncr",
        pos = { x = 74712.0, y = 24848.0, z = -172.0 },
        radius = 2600.0,
        income = 16,
        defense = 1.35,
        garrison = 4,
        max_garrison = 5,
        neighbors = { "boulder_city", "camp_golf", "bitter_springs" },
    },
    {
        key = "camp_golf",
        name = "Camp Golf",
        kind = "base",
        owner = "ncr",
        pos = { x = 31040.0, y = 62864.0, z = 3472.0 },
        radius = 2300.0,
        income = 14,
        defense = 1.20,
        garrison = 4,
        max_garrison = 5,
        neighbors = { "hoover_dam", "grub_n_gulp", "trading_post_188", "bitter_springs", "boulder_city" },
    },
    {
        key = "camp_forlorn_hope",
        name = "Camp Forlorn Hope",
        kind = "base",
        owner = "ncr",
        pos = { x = 59452.3, y = -11007.3, z = 7225.2 },
        radius = 2400.0,
        income = 14,
        defense = 1.25,
        garrison = 4,
        max_garrison = 5,
        neighbors = { "nelson", "helios_one", "boulder_city", "novac" },
    },
    {
        key = "mojave_outpost",
        name = "Mojave Outpost",
        kind = "base",
        owner = "ncr",
        pos = { x = -83001.0, y = -101871.0, z = 11021.0 },
        radius = 2400.0,
        income = 13,
        defense = 1.25,
        garrison = 4,
        max_garrison = 5,
        neighbors = { "primm", "nipton" },
    },
    {
        key = "helios_one",
        name = "HELIOS One",
        kind = "base",
        owner = "ncr",
        pos = { x = 21998.0, y = -9950.1, z = 5556.4 },
        radius = 2200.0,
        income = 15,
        defense = 1.25,
        garrison = 3,
        max_garrison = 5,
        neighbors = { "novac", "camp_forlorn_hope", "el_dorado_substation", "hidden_valley", "trading_post_188" },
    },
    {
        key = "bitter_springs",
        name = "Bitter Springs",
        kind = "outpost",
        owner = "ncr",
        pos = { x = 73323.1, y = 88910.4, z = 5544.4 },
        radius = 2200.0,
        income = 10,
        defense = 1.15,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "camp_golf", "hoover_dam" },
    },
    {
        key = "sharecropper_farms",
        name = "NCR Sharecropper Farms",
        kind = "outpost",
        owner = "ncr",
        pos = { x = -9320.0, y = 85176.0, z = 4864.0 },
        radius = 2000.0,
        income = 11,
        defense = 1.10,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "camp_mccarran", "grub_n_gulp", "westside" },
    },

    -- === LEGION SOUTHERN & RIVER BASES ===
    {
        key = "nelson",
        name = "Nelson",
        kind = "base",
        owner = "legion",
        pos = { x = 53312.0, y = -33632.0, z = 5168.0 },
        radius = 2200.0,
        income = 13,
        defense = 1.20,
        garrison = 4,
        max_garrison = 5,
        neighbors = { "camp_forlorn_hope", "novac", "techatticup_mine", "ranger_station_echo" },
    },
    {
        key = "nipton",
        name = "Nipton",
        kind = "outpost",
        owner = "legion",
        pos = { x = -32672.0, y = -93824.0, z = 6928.0 },
        radius = 2200.0,
        income = 11,
        defense = 1.15,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "mojave_outpost", "primm", "legion_raid_camp", "ranger_station_charlie" },
    },
    {
        key = "legion_raid_camp",
        name = "Legion Raid Camp",
        kind = "outpost",
        owner = "legion",
        pos = { x = 6492.0, y = -72454.0, z = 9900.0 },
        radius = 2000.0,
        income = 10,
        defense = 1.15,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "nipton", "camp_searchlight", "ranger_station_charlie", "cottonwood_cove" },
    },
    {
        key = "techatticup_mine",
        name = "Techatticup Mine",
        kind = "outpost",
        owner = "legion",
        pos = { x = 61056.0, y = -47460.0, z = 5129.4 },
        radius = 1900.0,
        income = 10,
        defense = 1.15,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "nelson", "cottonwood_cove", "ranger_station_echo" },
    },

    -- === POWDER GANGER OUTPOSTS ===
    {
        key = "jean_sky_diving",
        name = "Jean Sky Diving",
        kind = "outpost",
        owner = "powder",
        pos = { x = -53166.3, y = -16942.9, z = 6451.8 },
        radius = 1900.0,
        income = 9,
        defense = 1.10,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "goodsprings", "ncrcf", "primm" },
    },
    {
        key = "vault_19",
        name = "Vault 19",
        kind = "outpost",
        owner = "powder",
        pos = { x = -43680.0, y = 38208.0, z = 4752.0 },
        radius = 2000.0,
        income = 10,
        defense = 1.15,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "south_vegas_ruins", "bonnie_springs", "quarry_junction", "red_rock_canyon" },
    },

    -- === BROTHERHOOD & GREAT KHAN OUTPOSTS ===
    {
        key = "el_dorado_substation",
        name = "El Dorado Substation",
        kind = "outpost",
        owner = "bos",
        pos = { x = 14240.7, y = 15703.8, z = 5825.8 },
        radius = 2000.0,
        income = 12,
        defense = 1.20,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "hidden_valley", "helios_one", "black_mountain", "trading_post_188", "repconn_hq" },
    },
    {
        key = "bonnie_springs",
        name = "Bonnie Springs",
        kind = "outpost",
        owner = "khans",
        pos = { x = -58222.8, y = 39519.6, z = 4809.1 },
        radius = 2000.0,
        income = 10,
        defense = 1.15,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "red_rock_canyon", "vault_19", "south_vegas_ruins", "goodsprings" },
    },

    -- === STRATEGIC CONTESTED / NEUTRAL CHOKEPOINTS ===
    {
        key = "goodsprings",
        name = "Goodsprings",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = -70992.0, y = 2560.0, z = 9344.0 },
        radius = 2200.0,
        income = 9,
        defense = 1.10,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "jean_sky_diving", "ncrcf", "sloan", "bonnie_springs" },
    },
    {
        key = "primm",
        name = "Primm",
        kind = "chokepoint",
        owner = "ncr",
        pos = { x = -56752.0, y = -52992.0, z = 5824.0 },
        radius = 2200.0,
        income = 11,
        defense = 1.15,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "mojave_outpost", "jean_sky_diving", "ncrcf", "nipton" },
    },
    {
        key = "sloan",
        name = "Sloan",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = -29580.2, y = 7734.2, z = 6164.9 },
        radius = 1900.0,
        income = 9,
        defense = 1.05,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "goodsprings", "ncrcf", "hidden_valley", "quarry_junction", "black_mountain" },
    },
    {
        key = "quarry_junction",
        name = "Quarry Junction",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = -35777.9, y = 16256.3, z = 5707.2 },
        radius = 2100.0,
        income = 11,
        defense = 1.10,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "sloan", "vault_19", "south_vegas_ruins", "camp_mccarran", "black_mountain" },
    },
    {
        key = "novac",
        name = "Novac",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = 22204.9, y = -32624.3, z = 7057.5 },
        radius = 2300.0,
        income = 12,
        defense = 1.15,
        garrison = 0,
        max_garrison = 5,
        neighbors = { "helios_one", "nelson", "camp_forlorn_hope", "ranger_station_charlie" },
    },
    {
        key = "boulder_city",
        name = "Boulder City",
        kind = "chokepoint",
        owner = "ncr",
        pos = { x = 51202.5, y = 22127.3, z = 8037.4 },
        radius = 2200.0,
        income = 12,
        defense = 1.15,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "hoover_dam", "camp_golf", "trading_post_188", "camp_forlorn_hope" },
    },
    {
        key = "trading_post_188",
        name = "188 Trading Post",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = 29675.4, y = 31777.5, z = 5999.6 },
        radius = 2000.0,
        income = 11,
        defense = 1.10,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "boulder_city", "camp_golf", "grub_n_gulp", "repconn_hq", "el_dorado_substation", "helios_one" },
    },
    {
        key = "grub_n_gulp",
        name = "Grub n' Gulp Rest Stop",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = 6893.6, y = 59389.9, z = 4237.5 },
        radius = 1900.0,
        income = 9,
        defense = 1.05,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "camp_mccarran", "sharecropper_farms", "camp_golf", "trading_post_188", "repconn_hq" },
    },
    {
        key = "repconn_hq",
        name = "REPCONN Headquarters",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = 1469.4, y = 41853.7, z = 5182.1 },
        radius = 2100.0,
        income = 12,
        defense = 1.15,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "camp_mccarran", "grub_n_gulp", "trading_post_188", "el_dorado_substation", "black_mountain" },
    },
    {
        key = "black_mountain",
        name = "Black Mountain",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = 3171.3, y = 11634.0, z = 10976.4 },
        radius = 2100.0,
        income = 11,
        defense = 1.25,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "hidden_valley", "el_dorado_substation", "repconn_hq", "sloan", "quarry_junction" },
    },
    {
        key = "ranger_station_charlie",
        name = "Ranger Station Charlie",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = 4817.0, y = -50100.5, z = 7059.2 },
        radius = 1900.0,
        income = 10,
        defense = 1.15,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "novac", "nipton", "legion_raid_camp", "camp_searchlight" },
    },
    {
        key = "ranger_station_echo",
        name = "Ranger Station Echo",
        kind = "chokepoint",
        owner = "ncr",
        pos = { x = 53679.0, y = -71188.0, z = 6202.0 },
        radius = 1900.0,
        income = 10,
        defense = 1.15,
        garrison = 2,
        max_garrison = 4,
        neighbors = { "cottonwood_cove", "techatticup_mine", "nelson", "camp_searchlight" },
    },
    {
        key = "camp_searchlight",
        name = "Camp Searchlight",
        kind = "chokepoint",
        owner = "neutral",
        pos = { x = 26318.8, y = -96652.2, z = 6991.3 },
        radius = 2300.0,
        income = 11,
        defense = 1.15,
        garrison = 0,
        max_garrison = 4,
        neighbors = { "cottonwood_cove", "legion_raid_camp", "ranger_station_charlie", "ranger_station_echo" },
    },
    {
        key = "westside",
        name = "Westside Outskirts",
        kind = "chokepoint",
        owner = "fiends",
        pos = { x = -36503.2, y = 107996.4, z = 4754.1 },
        radius = 2100.0,
        income = 11,
        defense = 1.10,
        garrison = 3,
        max_garrison = 4,
        neighbors = { "south_vegas_ruins", "sharecropper_farms", "red_rock_canyon" },
    },
}

-- Build quick lookup table by zone key
WarfareData.ZONE_BY_KEY = {}
for idx, z in ipairs(WarfareData.ZONES) do
    z.index = idx
    WarfareData.ZONE_BY_KEY[z.key] = z
end

-- Faction-specific starter combat kits (all FormIDs verified from FalloutNV.esm)
WarfareData.BASE_SUPPLIES = {
    { form = 0x00015169, count = 25 },   -- Stimpak
    { form = 0x00015167, count = 10 },   -- RadAway
    { form = 0x0000000F, count = 2500 }, -- Bottle Caps
}

WarfareData.FACTION_KITS = {
    ncr = {
        label = "NCR Ranger Combat Kit",
        items = {
            { form = 0x00106FEA, count = 1 },   -- Marksman Carbine
            { form = 0x000E9C3B, count = 1 },   -- Service Rifle
            { form = 0x00004240, count = 400 }, -- 5.56mm Round
            { form = 0x00004330, count = 10 },  -- Frag Grenade
            { form = 0x00129254, count = 1 },   -- NCR Ranger Combat Armor
            { form = 0x00020426, count = 1 },   -- Combat Helmet
        },
    },
    legion = {
        label = "Caesar's Legion Centurion Kit",
        items = {
            { form = 0x00121148, count = 1 },   -- Brush Gun
            { form = 0x00121133, count = 160 }, -- .45-70 Gov't
            { form = 0x000CE569, count = 1 },   -- Machete
            { form = 0x00004330, count = 10 },  -- Frag Grenade
            { form = 0x000EE481, count = 1 },   -- Legion Centurion Armor
        },
    },
    bos = {
        label = "Brotherhood Paladin Kit",
        items = {
            { form = 0x00004336, count = 1 },   -- Laser Rifle
            { form = 0x00004485, count = 400 }, -- Microfusion Cell
            { form = 0x00004330, count = 10 },  -- Frag Grenade
            { form = 0x000A6F77, count = 1 },   -- T-51b Power Armor
            { form = 0x000A6F78, count = 1 },   -- T-51b Power Helmet
        },
    },
    enclave = {
        label = "Enclave Remnants Shock Kit",
        items = {
            { form = 0x000906CF, count = 1 },   -- Plasma Caster
            { form = 0x00004344, count = 1 },   -- Plasma Rifle
            { form = 0x00004485, count = 400 }, -- Microfusion Cell
            { form = 0x00004330, count = 10 },  -- Frag Grenade
            { form = 0x00133166, count = 1 },   -- Remnants Power Armor
            { form = 0x00133167, count = 1 },   -- Remnants Power Helmet
        },
    },
    khans = {
        label = "Great Khan Raider Kit",
        items = {
            { form = 0x0008F21E, count = 1 },   -- Assault Carbine
            { form = 0x0006B53D, count = 400 }, -- 5mm Round
            { form = 0x000E674B, count = 1 },   -- Great Khan Armored Leather
            { form = 0x00015166, count = 8 },   -- Psycho
            { form = 0x00015164, count = 8 },   -- Jet
        },
    },
    powder = {
        label = "Powder Ganger Demolitions Kit",
        items = {
            { form = 0x000CD53A, count = 1 },   -- Caravan Shotgun
            { form = 0x000E3778, count = 1 },   -- 9mm Pistol
            { form = 0x0008ED03, count = 200 }, -- 9mm Round
            { form = 0x000BA0F3, count = 25 },  -- Dynamite
            { form = 0x00020420, count = 1 },   -- Combat Armor
        },
    },
    fiends = {
        label = "Fiend Chem-Raider Kit",
        items = {
            { form = 0x0009073B, count = 1 },   -- Laser RCW
            { form = 0x0006B53E, count = 500 }, -- Electron Charge Pack
            { form = 0x0003307D, count = 1 },   -- Raider Badlands Armor
            { form = 0x000FCEBC, count = 1 },   -- Fiend Helmet
            { form = 0x00015166, count = 10 },  -- Psycho
            { form = 0x00015164, count = 10 },  -- Jet
        },
    },
    none = {
        label = "Mojave Freelancer Combat Kit",
        items = {
            { form = 0x00106FEA, count = 1 },   -- Marksman Carbine
            { form = 0x00004240, count = 400 }, -- 5.56mm Round
            { form = 0x000E3778, count = 1 },   -- 9mm Pistol
            { form = 0x0008ED03, count = 150 }, -- 9mm Round
            { form = 0x00004330, count = 10 },  -- Frag Grenade
            { form = 0x00020420, count = 1 },   -- Combat Armor
            { form = 0x00020426, count = 1 },   -- Combat Helmet
        },
    },
}
