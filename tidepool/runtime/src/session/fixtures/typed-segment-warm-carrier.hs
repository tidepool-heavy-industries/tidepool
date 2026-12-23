warmCarrierResult <- pure (Carrier.lateCarrierDouble baselinePlannedValue)
-- Calling segmentRecord here would itself demand another carrier group unless inlined.
say (tshow warmCarrierResult)
