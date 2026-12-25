-- A conversation has an agent or a skill, never both.
ALTER TABLE conversations ADD COLUMN skill_id TEXT REFERENCES skills(id) ON DELETE SET NULL;

-- Models the user found on Hugging Face, as catalog entries in JSON.
CREATE TABLE found_models (id TEXT PRIMARY KEY, entry TEXT NOT NULL);

UPDATE skills SET starters = '["Make this sound friendlier: ","Fix the spelling in this: "]' WHERE id = 'writing-helper';
UPDATE skills SET starters = '["What is 17.5% of 2,340?","How many miles is 42 km?"]' WHERE id = 'calculator-helper';
UPDATE skills SET starters = '["Save a note: ","What do my notes say about "]' WHERE id = 'notes';
