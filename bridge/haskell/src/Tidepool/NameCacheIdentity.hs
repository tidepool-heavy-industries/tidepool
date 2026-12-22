-- A GHC name belongs to the issuing unique supply and intern table. GHC may
-- rebox the NameCache, so identify the table by its mutable cell. Both fields
-- must be strict to detach the issuer from the HscEnv that supplied it.
module Tidepool.NameCacheIdentity (NameCacheIdentity, nameCacheIdentity, captureNameCacheIdentity) where

import Control.Concurrent.MVar (MVar)
import Control.Exception (evaluate)
import GHC.Types.Name.Cache (NameCache(nsNames, nsUniqChar), OrigNameCache)

data NameCacheIdentity = NameCacheIdentity !Char !(MVar OrigNameCache)
  deriving Eq

nameCacheIdentity :: NameCache -> NameCacheIdentity
nameCacheIdentity names = NameCacheIdentity (nsUniqChar names) (nsNames names)

-- IO can return an unevaluated product, even one with a strict issuer field.
captureNameCacheIdentity :: NameCache -> IO NameCacheIdentity
captureNameCacheIdentity = evaluate . nameCacheIdentity
