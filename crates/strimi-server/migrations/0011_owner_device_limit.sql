-- Owners are never held to a number of devices. Some were given one anyway.
UPDATE users SET device_limit = NULL WHERE role = 'owner';
