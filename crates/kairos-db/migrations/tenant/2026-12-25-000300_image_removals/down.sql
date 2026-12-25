-- KAIROS-T-0824, down. Kairos forgets the bytes of removed images that
-- another backend still holds. Those bytes stay in that backend.
DROP TABLE IF EXISTS image_removals;
