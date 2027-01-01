CREATE ROLE pioneer_reader LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
GRANT pg_read_all_data TO pioneer_reader;
CREATE DATABASE pioneer OWNER pioneer;
REVOKE CONNECT ON DATABASE postgres, template0, template1, pioneer FROM PUBLIC;
GRANT CONNECT ON DATABASE pioneer TO pioneer_reader;
\connect pioneer
CREATE EXTENSION vector;
