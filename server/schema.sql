-- Schéma D1 du serveur de classement Cydera.
CREATE TABLE IF NOT EXISTS accounts (
  id TEXT PRIMARY KEY,            -- identifiant public aléatoire (hex)
  email_hash TEXT NOT NULL UNIQUE,-- SHA-256 de l'adresse (jamais l'adresse en clair)
  prenom TEXT NOT NULL,
  nom TEXT NOT NULL,
  display TEXT NOT NULL DEFAULT '',  -- nom déjà formaté selon le réglage de l'utilisateur
  verified INTEGER NOT NULL DEFAULT 0,
  participe INTEGER NOT NULL DEFAULT 0,
  is_public INTEGER NOT NULL DEFAULT 0,
  show_total INTEGER NOT NULL DEFAULT 0,
  show_subjects INTEGER NOT NULL DEFAULT 0,
  show_hours INTEGER NOT NULL DEFAULT 0,
  show_streak INTEGER NOT NULL DEFAULT 0,
  streak INTEGER,
  studying_subject TEXT,           -- matière abrégée en cours de révision (NULL = personne ne révise)
  github TEXT,                     -- nom GitHub dont la photo s'affiche au classement (NULL = aucune)
  studying_at INTEGER,             -- dernier signal de présence (ms) ; périmé après PRESENCE_TTL
  proof_hash TEXT,                 -- SHA-256 de la preuve d'accès à la boîte mail (reprise du compte sur un autre appareil)
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS days (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  day TEXT NOT NULL,              -- YYYY-MM-DD
  secs INTEGER NOT NULL DEFAULT 0,
  subjects TEXT,                  -- JSON {matière: secondes} ou NULL
  hours TEXT,                     -- JSON [24 secondes] ou NULL
  PRIMARY KEY (account_id, day)
);
CREATE INDEX IF NOT EXISTS days_by_day ON days(day);
CREATE TABLE IF NOT EXISTS codes (
  email_hash TEXT PRIMARY KEY,
  code_hash TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  tries INTEGER NOT NULL DEFAULT 0,
  sent_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS tokens (
  token_hash TEXT PRIMARY KEY,    -- SHA-256 du jeton d'un appareil (un compte peut en avoir plusieurs)
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE
);
