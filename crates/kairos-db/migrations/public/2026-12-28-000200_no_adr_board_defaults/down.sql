-- The default columns of an ADR board, as the server seeded them.
INSERT INTO public.system_board_defaults (board_level, columns, transitions) VALUES
    ('adr',
     E'Draft\nDiscussion\nDecided\nSuperseded',
     E'Draft -> Discussion\nDiscussion -> Decided\nDecided -> Superseded')
ON CONFLICT (board_level) DO NOTHING;
