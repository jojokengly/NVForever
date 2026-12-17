-- Bunker Rounds: the map and the things in it, as data. main.luau builds and runs it.
--
-- The bunker is NVForever's own layout (not a copy of any other game's map): four rooms
-- of the game's Utility kit on a 256-unit grid, joined by doorways that cost points to
-- clear, with window pockets in the outer walls where the zombies come in.
--
--   j
--   7      [N]               [N]
--   6   +---------+       +---------+
--   5 [W]Barracks ==D4====  Workshop [E]
--   4   +---------+       +---------+
--   3       D2                D3
--   2   +-----------+     +---------+
--   1 [W] Pump Room  =D1==  Radio   [E]
--   0   +-----------+     +---------+
--  -1     [S]   [S]          [S]
--      0  1  2  3  4  5  6  7  8   i
--
-- Every record named here is the game's own (FalloutNV.esm); the mod ships none of it.
-- Each entry gives the Editor ID (looked up first) and the FormID within FalloutNV.esm
-- (the fallback), both read from the data with `fnvtool esm decode`.

Layout = {}

Layout.TILE = 256

-- Utility kit pieces. At angle 0 a Wall piece has its wall on +y, a corner on -x and +y,
-- an alcove walls on +y and both x sides (open to -y), a room-to-room piece walls on both
-- x sides (open along y). Angles turn clockwise seen from above, as placed references do
-- in the game's own interiors (RocketLabBasement uses the same pieces this way).
Layout.pieces = {
    mid = { "UtlRmMid01", 0x2EB85 },
    wall = { "UtlRmWall01", 0x2EB86 },
    corner = { "UtlRmCorIn01", 0x2EB88 },
    alcove = { "UtlRmAlcove01", 0x2F8B5 },
    connector = { "UtlRmToRm01", 0x30194 },
    column = { "UtlRmFreeCol01", 0x2EB83 },
    plank = { "WoodPlanks01NV", 0x93682 },
    barricade = { "DoorBarricade", 0x78578 },
    crate = { "HVEnclaveContainerStatic", 0xE50A1 },
}

Layout.rooms = {
    { key = "pump", name = "Pump Room", i0 = 0, i1 = 3, j0 = 0, j1 = 2, start = true },
    { key = "radio", name = "Radio Room", i0 = 5, i1 = 7, j0 = 0, j1 = 2 },
    { key = "barracks", name = "Barracks", i0 = 0, i1 = 2, j0 = 4, j1 = 6 },
    { key = "workshop", name = "Workshop", i0 = 5, i1 = 7, j0 = 4, j1 = 6 },
}

-- Doorways: connector tiles between two rooms, along `axis`, blocked until bought.
Layout.doors = {
    { key = "pump-radio", tiles = { { 4, 1 } }, axis = "x", rooms = { "pump", "radio" }, cost = 750 },
    { key = "pump-barracks", tiles = { { 1, 3 } }, axis = "y", rooms = { "pump", "barracks" }, cost = 750 },
    { key = "radio-workshop", tiles = { { 6, 3 } }, axis = "y", rooms = { "radio", "workshop" }, cost = 1000 },
    { key = "barracks-workshop", tiles = { { 3, 5 }, { 4, 5 } }, axis = "x", rooms = { "barracks", "workshop" }, cost = 1000 },
}

-- Windows: a pocket tile outside a room's wall on `side` (the direction from the room to
-- the pocket). Zombies appear in the pocket and break the planks to get in.
Layout.windows = {
    { key = "pump-south", room = "pump", pocket = { 1, -1 }, side = "S" },
    { key = "pump-southeast", room = "pump", pocket = { 3, -1 }, side = "S" },
    { key = "pump-west", room = "pump", pocket = { -1, 1 }, side = "W" },
    { key = "radio-south", room = "radio", pocket = { 6, -1 }, side = "S" },
    { key = "radio-east", room = "radio", pocket = { 8, 1 }, side = "E" },
    { key = "barracks-west", room = "barracks", pocket = { -1, 5 }, side = "W" },
    { key = "barracks-north", room = "barracks", pocket = { 1, 7 }, side = "N" },
    { key = "workshop-east", room = "workshop", pocket = { 8, 5 }, side = "E" },
    { key = "workshop-north", room = "workshop", pocket = { 6, 7 }, side = "N" },
}

Layout.BOARDS = 5

-- Weapons: the weapon, its first ammo, and the first-person model static that shows it
-- on a wall or above the crate (the weapon record's WNAM). `clip` from its DATA.
Layout.weapons = {
    pistol9 = { name = "9mm Pistol", weap = { "WeapNV9mmPistol", 0xE3778 }, ammo = { "Ammo9mm", 0x8ED03 }, show = 0xE7653, clip = 13 },
    varmint = { name = "Varmint Rifle", weap = { "WeapNVVarmintRifle", 0x7EA24 }, ammo = { "Ammo556mm", 0x4240 }, show = 0xDA122, clip = 5 },
    caravan = { name = "Caravan Shotgun", weap = { "WeapNVCaravanShotgun", 0xCD53A }, ammo = { nil, 0xE86F2 }, show = 0xE490B, clip = 2 },
    smg9 = { name = "9mm Submachine Gun", weap = { "WeapNV9mmSubmachineGun", 0x8F217 }, ammo = { "Ammo9mm", 0x8ED03 }, show = 0xEA620, clip = 30 },
    service = { name = "Service Rifle", weap = { "WeapNVServiceRifle", 0xE9C3B }, ammo = { "Ammo556mm", 0x4240 }, show = 0x10FD0B, clip = 20 },
    trail = { name = "Trail Carbine", weap = { "WeapNVTrailCarbine", 0xCD539 }, ammo = { nil, 0x2937E }, show = 0xD7754, clip = 8 },
    hunting = { name = "Hunting Shotgun", weap = { "WeapNVHuntingShotgun", 0x8ED0B }, ammo = { nil, 0x8ECF5 }, show = 0xE712D, clip = 5 },
    carbine = { name = "Assault Carbine", weap = { "WeapNVAssaultCarbine", 0x8F21E }, ammo = { "Ammo5mm", 0x6B53D }, show = 0x10FD0D, clip = 24 },
    marksman = { name = "Marksman Carbine", weap = { "WeapNVMarksmanCarbine", 0x106FEA }, ammo = { "Ammo556mm", 0x4240 }, show = 0x10FD10, clip = 20 },
    riot = { name = "Riot Shotgun", weap = { "WeapNVRiotShotgun", 0x8ED0A }, ammo = { nil, 0x8ECF5 }, show = 0x147619, clip = 12 },
    lmg = { name = "Light Machine Gun", weap = { "WeapNVLightMachineGun", 0x906DF }, ammo = { "Ammo556mm", 0x4240 }, show = 0x14443D, clip = 90 },
    minigun = { name = "Minigun", weap = { "WeapMinigun", 0x433F }, ammo = { "Ammo5mm", 0x6B53D }, show = 0xA1ABE, clip = 240 },
    plasma = { name = "Plasma Rifle", weap = { "WeapPlasmaRifle", 0x4344 }, ammo = { nil, 0x4485 }, show = 0x58C00, clip = 24 },
    rcw = { name = "Laser RCW", weap = { "WeapNVLaserRCW", 0x9073B }, ammo = { "AmmoElectronChargePack", 0x6B53E }, show = 0x140522, clip = 60 },
    gauss = { name = "Gauss Rifle", weap = { "WeapNVGaussRifle", 0x15837B }, ammo = { nil, 0x4485 }, show = 0x15837A, clip = 5 },
    amr = { name = "Anti-Materiel Rifle", weap = { "WeapNVAntiMaterielRifle", 0x8F21C }, ammo = { "Ammo50MG", 0x8ECFF }, show = 0x129A40, clip = 8 },
    smg127 = { name = "12.7mm Submachine Gun", weap = { "WeapNV127mmSubmachineGun", 0x1429D1 }, ammo = { nil, 0x1429CF }, show = 0x14761B, clip = 21 },
    laser = { name = "Laser Rifle", weap = { "WeapLaserRifle", 0x4336 }, ammo = { nil, 0x4485 }, show = 0x26051, clip = 24 },
    caster = { name = "Plasma Caster", weap = { "WeapNVPlasmaCaster", 0x906CF }, ammo = { nil, 0x4485 }, show = 0x14E18B, clip = 10 },
    multiplas = { name = "Multiplas Rifle", weap = { "WeapNVMultiplasRifle", 0x121168 }, ammo = { nil, 0x4485 }, show = 0x15EC36, clip = 30 },
    flamer = { name = "Flamer", weap = { "WeapFlamer", 0x432D }, ammo = { nil, 0x29371 }, show = 0x6184F, clip = 60 },
    missile = { name = "Missile Launcher", weap = { "WeapMissileLauncher", 0x4340 }, ammo = { nil, 0x29383 }, show = 0xA250D, clip = 1 },
    grenade = { name = "Grenade Launcher", weap = { "WeapNVGrenadeLauncher", 0x7EA25 }, ammo = { nil, 0x7EA26 }, show = 0x136F96, clip = 4 },
    repeater = { name = "Cowboy Repeater", weap = { "WeapNVCowboyRepeater", 0x8F21A }, ammo = { "Ammo357Magnum", 0x8ED02 }, show = 0xA473A, clip = 7 },
}

Layout.START_WEAPON = "pistol9"

-- Wall weapons: on the wall `side` of a room's corner `tile`, moved `shift` units along it
-- away from the corner's pillar (the middle of a plain wall piece is a deep recess). Buying again when it is owned buys ammo at half the price.
Layout.wallbuys = {
    { key = "varmint", room = "pump", tile = { 0, 2 }, side = "N", shift = { 48, 0 }, weapon = "varmint", price = 300 },
    { key = "caravan", room = "pump", tile = { 0, 0 }, side = "W", shift = { 0, 48 }, weapon = "caravan", price = 500 },
    { key = "service", room = "radio", tile = { 7, 2 }, side = "N", shift = { -48, 0 }, weapon = "service", price = 600 },
    { key = "smg9", room = "radio", tile = { 5, 0 }, side = "S", shift = { 48, 0 }, weapon = "smg9", price = 1000 },
    { key = "trail", room = "barracks", tile = { 0, 4 }, side = "W", shift = { 0, 48 }, weapon = "trail", price = 750 },
    { key = "hunting", room = "barracks", tile = { 2, 6 }, side = "N", shift = { -48, 0 }, weapon = "hunting", price = 1200 },
    { key = "carbine", room = "workshop", tile = { 7, 6 }, side = "E", shift = { 0, -48 }, weapon = "carbine", price = 1200 },
    { key = "marksman", room = "workshop", tile = { 5, 4 }, side = "S", shift = { 48, 0 }, weapon = "marksman", price = 1500 },
}

-- How far from a tile's middle a weapon hangs on its wall, and how high.
Layout.WALL_DEPTH = 86
Layout.WALL_HEIGHT = 118

-- The mystery crate: the tiles it can stand in the middle of, the first where it starts;
-- `side` is the way the player faces it (its length lies across that way).
Layout.crate_spots = {
    { room = "pump", tile = { 2, 2 }, side = "N" },
    { room = "radio", tile = { 7, 0 }, side = "E" },
    { room = "barracks", tile = { 0, 6 }, side = "W" },
    { room = "workshop", tile = { 5, 6 }, side = "N" },
}
Layout.CRATE_COST = 950
Layout.crate_pool = {
    "riot", "lmg", "minigun", "plasma", "rcw", "gauss", "amr", "smg127", "laser", "caster",
    "multiplas", "flamer", "missile", "grenade", "repeater", "hunting", "carbine", "marksman",
}

-- Zombies: feral ghouls, tougher kinds as the rounds go on.
Layout.zombies = {
    { "CrFeralGhoul1A", 0x9FAFA, from_round = 1, weight = 10 },
    { "CrFeralGhoul2A", 0x9FAFB, from_round = 3, weight = 6 },
    { "FeralGhoulJumpsuit", 0x145E6E, from_round = 5, weight = 4 },
    { "VCrTier3FeralGhoulGlowingOne", 0x167ED0, from_round = 8, weight = 1 },
    { "VCrTier4FeralGhoul4A", 0x167ED7, from_round = 10, weight = 2 },
}

Layout.START_POINTS = 500
Layout.POINTS_HIT = 10
Layout.POINTS_KILL = 60
Layout.POINTS_BOARD = 10
Layout.BOARD_POINTS_PER_ROUND = 100
Layout.MAX_ALIVE = 12
