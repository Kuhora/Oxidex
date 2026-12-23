SELECT format('CREATE ROLE oxidex_catalog_reader LOGIN PASSWORD %L', rolpassword)
FROM pg_authid WHERE rolname = 'oxidex_probe' \gexec

CREATE SCHEMA "Sales Ω";
CREATE SCHEMA warehouse;
CREATE SCHEMA catalog_empty;
CREATE SCHEMA catalog_hidden;
CREATE SCHEMA "Paged";
CREATE SCHEMA catalog_pressure;

CREATE TABLE warehouse."Orders" (
    id bigint PRIMARY KEY,
    private_note text
);
CREATE TABLE "Sales Ω"."Orders" (
    "Order ""ref" bigint CONSTRAINT sales_pk PRIMARY KEY,
    "cód Ref" numeric(20,4) DEFAULT 7.1250,
    destination bigint CONSTRAINT sales_fk REFERENCES warehouse."Orders" (id)
);
ALTER TABLE warehouse."Orders" ADD CONSTRAINT orders_cover UNIQUE (id) INCLUDE (private_note);
CREATE VIEW "Sales Ω"."Monthly ∑" AS SELECT "Order ""ref", "cód Ref" FROM "Sales Ω"."Orders";
CREATE TABLE "Sales Ω"."Records ""Ω" (
    group_id integer,
    "Item ""ref" integer,
    amount numeric(20,4),
    PRIMARY KEY (group_id, "Item ""ref") INCLUDE (amount)
);
INSERT INTO "Sales Ω"."Records ""Ω"
SELECT (i - 1) / 32, i, CASE WHEN i <> 1 THEN i + 0.1250 END
FROM generate_series(67, 1, -1) AS g(i);
CREATE TABLE "Sales Ω".records_without_key (id integer);
CREATE TABLE "Sales Ω".records_over_budget (id integer PRIMARY KEY, note text);
-- Row 65 is the lookahead for page two. Only page three exceeds the byte budget.
INSERT INTO "Sales Ω".records_over_budget
SELECT i, CASE WHEN i = 66 THEN repeat('x', 300000) ELSE 'ok' END FROM generate_series(1, 66) AS g(i);
INSERT INTO "Sales Ω".records_without_key SELECT 1 FROM generate_series(1, 67);
CREATE TABLE "Sales Ω".editable_records (id bigint PRIMARY KEY, note text NOT NULL, quantity smallint NOT NULL);
INSERT INTO "Sales Ω".editable_records VALUES (1, 'initial', 7), (2, 'protected', 5);
CREATE TABLE warehouse.no_reader_access (id integer);
CREATE TABLE catalog_hidden.secret (id integer);
CREATE TABLE public.committed_catalog_fixture (id integer);

SELECT format('CREATE TABLE "Paged".%I (id integer)', 'item_' || lpad(i::text, 2, '0'))
FROM generate_series(1,35) AS g(i) \gexec

SELECT format('CREATE TABLE catalog_pressure.%I (id integer)', 'relation_' || lpad(i::text, 3, '0'))
FROM generate_series(1,520) AS g(i) \gexec

SELECT format('CREATE SCHEMA %I', 'page_schema_' || lpad(i::text, 2, '0'))
FROM generate_series(1,34) AS g(i) \gexec

GRANT USAGE ON SCHEMA "Sales Ω", warehouse, catalog_empty TO oxidex_catalog_reader;
GRANT SELECT ON "Sales Ω"."Orders", "Sales Ω"."Monthly ∑" TO oxidex_catalog_reader;
GRANT SELECT ON "Sales Ω".editable_records TO oxidex_catalog_reader;
GRANT SELECT (id) ON warehouse."Orders" TO oxidex_catalog_reader;

CREATE TABLE public.loss_probe (id integer PRIMARY KEY, note text);
INSERT INTO public.loss_probe VALUES (1, 'original');
CREATE SEQUENCE public.update_attempts;
CREATE SEQUENCE public.commit_attempts;
CREATE FUNCTION public.interrupt_record() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_NAME = 'during_update' THEN
        PERFORM nextval('public.update_attempts');
        IF NEW.note <> 'interrupt update' THEN RETURN NEW; END IF;
    ELSE
        PERFORM nextval('public.commit_attempts');
    END IF;
    PERFORM pg_terminate_backend(pg_backend_pid());
    PERFORM pg_sleep(2);
    RAISE EXCEPTION 'expected backend termination';
END
$$;
CREATE TRIGGER during_update AFTER UPDATE ON public.loss_probe
    FOR EACH ROW EXECUTE FUNCTION public.interrupt_record();
CREATE CONSTRAINT TRIGGER during_commit AFTER UPDATE ON public.loss_probe
    DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.interrupt_record();

CREATE SEQUENCE public.creation_attempts;
CREATE FUNCTION public.interrupt_creation() RETURNS event_trigger LANGUAGE plpgsql AS $$
BEGIN
    IF EXISTS (SELECT FROM pg_event_trigger_ddl_commands()
               WHERE object_identity = 'warehouse.interrupt_creation') THEN
        PERFORM nextval('public.creation_attempts');
        PERFORM pg_terminate_backend(pg_backend_pid());
        PERFORM pg_sleep(2);
        RAISE EXCEPTION 'expected backend termination';
    END IF;
END
$$;
CREATE EVENT TRIGGER interrupt_creation ON ddl_command_end
    WHEN TAG IN ('CREATE TABLE') EXECUTE FUNCTION public.interrupt_creation();

-- Pause inside DROP, after the designer has locked and checked the original OID.
CREATE FUNCTION public.pause_schema_swap() RETURNS event_trigger LANGUAGE plpgsql AS $$
BEGIN
    IF position('DROP TABLE "catalog_empty"."swap_' in current_query()) > 0 THEN
        PERFORM pg_advisory_xact_lock(7301);
    END IF;
END
$$;
CREATE EVENT TRIGGER pause_schema_swap ON ddl_command_start
    WHEN TAG IN ('DROP TABLE') EXECUTE FUNCTION public.pause_schema_swap();
