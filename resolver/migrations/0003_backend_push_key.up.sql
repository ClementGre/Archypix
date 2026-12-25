ALTER TABLE backends
    ADD COLUMN push_key TEXT; -- public key every push of this backend is signed with; bound at its first one
