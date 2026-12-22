SELECT pg_catalog.current_setting('default_transaction_read_only') = 'on' AS transaction_default,
    NOT (r.rolsuper OR r.rolcreaterole OR r.rolcreatedb OR r.rolreplication OR r.rolbypassrls) AS restricted_attributes,
    NOT EXISTS (SELECT FROM pg_catalog.pg_auth_members WHERE member = r.oid) AS no_memberships,
    NOT EXISTS (
        SELECT FROM pg_catalog.pg_shdepend AS d
        WHERE d.refclassid = 'pg_catalog.pg_authid'::pg_catalog.regclass
          AND d.refobjid = r.oid AND d.deptype = 'o'
          AND (d.dbid = 0 OR d.dbid = (SELECT oid FROM pg_catalog.pg_database WHERE datname = pg_catalog.current_database()))
    ) AS no_ownership,
    NOT EXISTS (
        SELECT FROM pg_catalog.pg_parameter_acl AS a
        WHERE pg_catalog.has_parameter_privilege(a.parname, 'SET,ALTER SYSTEM')
    ) AND NOT EXISTS (
        SELECT FROM pg_catalog.pg_foreign_server AS s
        WHERE pg_catalog.has_server_privilege(s.oid, 'USAGE')
    ) AND NOT EXISTS (
        SELECT FROM pg_catalog.pg_foreign_data_wrapper AS f
        WHERE pg_catalog.has_foreign_data_wrapper_privilege(f.oid, 'USAGE')
    ) AS restricted_infrastructure,
    NOT EXISTS (
        SELECT FROM pg_catalog.pg_database AS d
        WHERE d.datname = pg_catalog.current_database()
          AND (d.datdba = r.oid OR pg_catalog.has_database_privilege(d.oid, 'CREATE,TEMP'))
    ) AS restricted_database,
    NOT EXISTS (
        SELECT FROM pg_catalog.pg_namespace AS n
        WHERE n.nspowner = r.oid OR pg_catalog.has_schema_privilege(n.oid, 'CREATE')
    ) AS restricted_schemas,
    NOT EXISTS (
        SELECT FROM pg_catalog.pg_proc AS p JOIN pg_catalog.pg_namespace AS n ON n.oid = p.pronamespace
        WHERE p.proowner = r.oid OR (
            pg_catalog.has_schema_privilege(n.oid, 'USAGE') AND pg_catalog.has_function_privilege(p.oid, 'EXECUTE')
            AND (
                (p.prosecdef AND n.nspname NOT IN ('pg_catalog', 'information_schema'))
                OR (n.nspname = 'pg_catalog' AND p.proname IN (
                    'lo_creat', 'lo_create', 'lo_from_bytea', 'lo_import', 'lo_export', 'lo_put',
                    'lo_unlink', 'lo_truncate', 'lo_truncate64', 'lowrite', 'pg_logical_emit_message'
                ))
            )
        )
    ) AS restricted_routines,
    NOT EXISTS (
        SELECT FROM pg_catalog.pg_class AS c
        WHERE c.relowner = r.oid OR CASE
            WHEN c.relkind IN ('r', 'p', 'v', 'm', 'f') THEN
                pg_catalog.has_table_privilege(c.oid, 'INSERT,DELETE,TRUNCATE,REFERENCES,TRIGGER')
                OR pg_catalog.has_any_column_privilege(c.oid, 'INSERT,REFERENCES')
                -- UPDATE on this built-in view is equivalent to session-local SET.
                OR (c.oid <> 'pg_catalog.pg_settings'::pg_catalog.regclass AND (
                    pg_catalog.has_table_privilege(c.oid, 'UPDATE')
                    OR pg_catalog.has_any_column_privilege(c.oid, 'UPDATE')
                ))
                OR CASE WHEN pg_catalog.current_setting('server_version_num')::integer >= 170000
                        THEN pg_catalog.has_table_privilege(c.oid, 'MAINTAIN') ELSE false END
            WHEN c.relkind = 'S' THEN pg_catalog.has_sequence_privilege(c.oid, 'USAGE,UPDATE')
            ELSE false
        END
    ) AS restricted_relations
FROM pg_catalog.pg_roles AS r
WHERE r.rolname = current_user AND current_user = session_user;
