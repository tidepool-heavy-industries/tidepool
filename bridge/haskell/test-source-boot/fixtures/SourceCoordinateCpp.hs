{-# LANGUAGE CPP #-}
module SourceCoordinateCpp (sourceFile, partial) where

sourceFile :: String
sourceFile = __FILE__

#line 77 "AuthoredCPP.hs"
partial :: Maybe Int -> Int
partial (Just value) = value
