UPDATE profiles_rep_periods SET value =
    CASE WHEN floor((timestep-1)/24)::INTEGER % 2 = 0 THEN 0.0 ELSE 1.0 END
WHERE profile_name='solar-availability-2030';
UPDATE profiles_rep_periods SET value=1.0 WHERE profile_name='demand-demand-2030';
