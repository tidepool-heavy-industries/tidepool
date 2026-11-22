{-# LANGUAGE OverloadedStrings #-}

-- The manifest identifies complete World stage products. The transport contains
-- the canonical singleton bodies the receiving request still needs.
module Tidepool.WorldRowInventory (validateWorldRowSizes, writeWorldRowInventory) where

import Codec.CBOR.Encoding
import Codec.CBOR.Write (toStrictByteString, toLazyByteString)
import Control.Monad (foldM, forM_, unless, when)
import qualified Data.ByteString as BS
import qualified Data.Set as Set
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import Data.Word (Word64)
import System.FilePath ((</>))
import Tidepool.ArtifactBytes (ArtifactBytes, artifactBytes, captureArtifactBytes)
import Tidepool.ExactScope (FreshOutputSeals, writeFreshOutputStream)
import Tidepool.ExecutionEncode
  ( ModuleProductEncoding, moduleProductBytes, moduleProductDigest, moduleProductInput, moduleProductSize )
import Tidepool.Timing (emitCount)

-- Check the receiving InventoryDecodeLimits before the native seal forces any
-- singleton digest. Group bytes and the interface are already compiler-owned.
worldInventoryLimit :: Integer
worldInventoryLimit = 4 * 1024 * 1024 * 1024

checkWorldRowLimit :: String -> Integer -> Integer -> IO ()
checkWorldRowLimit field amount limit = when (amount > limit) $
  fail ("World module " ++ field ++ " " ++ show amount ++ " exceeds " ++ show limit)

validateWorldRowSizes :: [ModuleProductEncoding] -> IO ()
validateWorldRowSizes = go 0
  where
    go _ [] = pure ()
    go used (row:rest) = do
      let (unit,name,_,_) = moduleProductInput row
          len = moduleProductSize row
          next = used + len
      when (T.null unit || T.null name || len <= 0) (fail "World module row has empty owner or body")
      forM_ [unit,name] $ \field ->
        checkWorldRowLimit "owner name bytes" (toInteger (BS.length (TE.encodeUtf8 field))) (1024 * 1024)
      checkWorldRowLimit "singleton bytes" len (64 * 1024 * 1024)
      checkWorldRowLimit "expanded singleton bytes" next worldInventoryLimit
      go next rest

data WorldRowDelivery = WorldRowDelivery
  { deliveryOwners :: !(Set.Set (T.Text,T.Text))
  , deliveryDigests :: !(Set.Set BS.ByteString)
  , manifestEntries :: [BS.ByteString]
  , packBodies :: [BS.ByteString]
  , manifestEntryBytes :: !Integer
  , packBodyBytes :: !Integer
  , packBodyCount :: !Int
  }

writeWorldRowInventory :: Bool -> FilePath -> Set.Set (BS.ByteString,Word64) -> [ModuleProductEncoding]
  -> IO (FilePath,ArtifactBytes,Integer,(FreshOutputSeals,(FilePath,BS.ByteString)))
writeWorldRowInventory timing directory offered encodings = do
  -- A caller can stage a previously admitted ordinary product. Confirm the
  -- same limits before that route can request a manifest or a pack.
  validateWorldRowSizes encodings
  plan <- foldM addRow (WorldRowDelivery Set.empty Set.empty [] [] 0 0 0) encodings
  let manifestPath = directory </> "module-product-manifest.cbor"
      packPath = directory </> "module-product-pack.cbor"
      manifest = captureArtifactBytes (BS.concat
        (toStrictByteString (header "TPMODMAN" (Set.size (deliveryOwners plan))) : reverse (manifestEntries plan)))
      packHeader = header "TPMODPACK" (packBodyCount plan)
      packSize = wireSize packHeader + packBodyBytes plan
      manifestSize = toInteger (BS.length (artifactBytes manifest))
  BS.writeFile manifestPath (artifactBytes manifest)
  (packSeal,packDigest) <- writeFreshOutputStream packPath packSize
    (toLazyByteString (packHeader <> foldMap encodeBytes (reverse (packBodies plan))))
  emitCount timing "original_manifest_written_bytes" (fromInteger manifestSize)
  emitCount timing "original_pack_written_bytes" (fromInteger packSize)
  emitCount timing "original_pack_rows" (fromIntegral (packBodyCount plan))
  pure (manifestPath,manifest,manifestSize + packSize,(packSeal,(packPath,packDigest)))
  where
    header tag count = encodeListLen 3 <> encodeString tag <> encodeWord 1 <> encodeListLen (fromIntegral count)
    wireSize = toInteger . BS.length . toStrictByteString
    addRow WorldRowDelivery{deliveryOwners=owners,deliveryDigests=digests,manifestEntries=entries,
        packBodies=earlierBodies,manifestEntryBytes=entryBytes,packBodyBytes=bodyBytes,packBodyCount=bodyCount} row = do
      let (unit,name,_,_) = moduleProductInput row
          owner = (unit,name)
          digest = moduleProductDigest row
          len = moduleProductSize row
          key = (digest,fromInteger len)
          missing = Set.notMember key offered
          count = bodyCount + if missing then 1 else 0
          encodedLen = encodeWord64 (snd key)
          entry = toStrictByteString (encodeListLen 4 <> encodeString unit <> encodeString name
            <> encodedLen <> encodeBytes digest)
          entriesSize = entryBytes + toInteger (BS.length entry)
          -- Definite byte strings and unsigned integers have the same CBOR argument width.
          bodiesSize = bodyBytes + if missing then len + wireSize encodedLen else 0
          total = wireSize (header "TPMODMAN" (Set.size owners + 1)) + entriesSize
            + wireSize (header "TPMODPACK" count) + bodiesSize
      when (Set.member owner owners || Set.member digest digests)
        (fail "World module manifest repeats an owner or singleton")
      checkWorldRowLimit "manifest and pack bytes" total worldInventoryLimit
      bodies <- if missing then do
          let body = moduleProductBytes row
          unless (toInteger (BS.length body) == len) (fail "World singleton length differs from its encoding")
          pure (body : earlierBodies)
        else pure earlierBodies
      pure (WorldRowDelivery (Set.insert owner owners) (Set.insert digest digests)
        (entry : entries) bodies entriesSize bodiesSize count)
