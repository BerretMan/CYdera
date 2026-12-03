-- Photo de profil GitHub au classement (base déjà déployée) :
--   npx wrangler d1 execute cydera-classement --remote --file=migrations/0003_github.sql
-- À exécuter AVANT de déployer le Worker (qui lit la colonne), et une seule fois.
ALTER TABLE accounts ADD COLUMN github TEXT;
