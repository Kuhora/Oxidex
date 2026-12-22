SELECT format('CREATE ROLE %I LOGIN PASSWORD %L', login, rolpassword)
FROM pg_authid
CROSS JOIN unnest(ARRAY[
    'oxidex_reader', 'oxidex_inherited', 'oxidex_owner', 'oxidex_column_writer', 'oxidex_definer', 'oxidex_large_object',
    'oxidex_enum_owner', 'oxidex_collation_owner', 'oxidex_parameter_setter', 'oxidex_foreign_user'
]) AS login
WHERE rolname = 'oxidex_probe' \gexec

REVOKE TEMP ON DATABASE oxidex_probe FROM PUBLIC;
CREATE TABLE public.oxidex_policy_probe (id integer PRIMARY KEY);
INSERT INTO public.oxidex_policy_probe VALUES (1);
GRANT SELECT ON public.oxidex_policy_probe TO oxidex_reader;

CREATE ROLE oxidex_writer;
GRANT UPDATE ON public.oxidex_policy_probe TO oxidex_writer;
GRANT oxidex_writer TO oxidex_inherited;

CREATE TABLE public.oxidex_owned_table (id integer);
ALTER TABLE public.oxidex_owned_table OWNER TO oxidex_owner;
REVOKE ALL ON public.oxidex_owned_table FROM oxidex_owner;
CREATE TYPE public.oxidex_enum AS ENUM ('ready');
ALTER TYPE public.oxidex_enum OWNER TO oxidex_enum_owner;
CREATE COLLATION public.oxidex_collation FROM pg_catalog."C";
ALTER COLLATION public.oxidex_collation OWNER TO oxidex_collation_owner;
GRANT SET ON PARAMETER session_replication_role TO oxidex_parameter_setter;
CREATE FOREIGN DATA WRAPPER oxidex_fixture_fdw;
CREATE SERVER oxidex_fixture_server FOREIGN DATA WRAPPER oxidex_fixture_fdw;
GRANT USAGE ON FOREIGN SERVER oxidex_fixture_server TO oxidex_foreign_user;

GRANT UPDATE (id) ON public.oxidex_policy_probe TO oxidex_column_writer;

CREATE FUNCTION public.oxidex_policy_write() RETURNS void
LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog
AS 'UPDATE public.oxidex_policy_probe SET id = 2';
REVOKE ALL ON FUNCTION public.oxidex_policy_write() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.oxidex_policy_write() TO oxidex_definer;

SELECT format('REVOKE EXECUTE ON FUNCTION %s FROM PUBLIC', p.oid::regprocedure)
FROM pg_catalog.pg_proc AS p
WHERE p.pronamespace = 'pg_catalog'::regnamespace AND p.proname IN (
    'lo_creat', 'lo_create', 'lo_from_bytea', 'lo_import', 'lo_export', 'lo_put',
    'lo_unlink', 'lo_truncate', 'lo_truncate64', 'lowrite', 'pg_logical_emit_message'
) \gexec
GRANT EXECUTE ON FUNCTION pg_catalog.lo_create(oid) TO oxidex_large_object;
