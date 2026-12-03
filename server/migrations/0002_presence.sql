-- Présence « en train de réviser » (base déjà déployée) :
--   npx wrangler d1 execute cydera-classement --remote --file=migrations/0002_presence.sql
-- À n'exécuter qu'une fois (SQLite refuse d'ajouter deux fois la même colonne).
ALTER TABLE accounts ADD COLUMN studying_subject TEXT;
ALTER TABLE accounts ADD COLUMN studying_at INTEGER;
