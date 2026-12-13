-- A synthetic copy of the rows left by the original review demo.
CREATE TABLE IF NOT EXISTS qualifications (
    chad INTEGER PRIMARY KEY REFERENCES jobs(id),
    sales INTEGER NOT NULL UNIQUE REFERENCES jobs(id),
    batch TEXT NOT NULL, assessment TEXT, review TEXT, report TEXT
);
INSERT INTO jobs (id, request, prompt, agent) VALUES
    (3, 'monday', '/qualify demo', 'chad'),
    (4, 'sales:3', 'Check the lead list for Chad. Run #3.', 'sales');
INSERT INTO qualifications VALUES
    (3, 4, '{"leads":[{"id":"a"}]}', 'original assessment', 'original review',
     '{"rows":[{"verdict":"qualified"},{"verdict":"rejected"},{"verdict":"duplicate"},{"verdict":"review"}]}');
UPDATE jobs SET status='running' WHERE id=4;
UPDATE jobs SET status='complete',output='1 rejected' WHERE id=4;
UPDATE jobs SET status='running' WHERE id=3;
UPDATE jobs SET status='complete',output='1 qualified. No outreach sent.' WHERE id=3;
